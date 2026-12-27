//! A query is evaluated on one immutable revision. Cache only its byte ranges.
//! Moving the caret or the viewport never searches the full document again.
use super::*;
use input::{RangeDecoration, RangeDecorationCollection, RangeDecorationStyle};
use std::ops::Range;

const BLOCK: usize = 4096;
const MAX_MARKS: usize = 16_384;

struct Job {
    _task: Task<()>,
    _stop: CancelOnDrop,
}

enum Index {
    Full(Vec<Range<usize>>),
    Dense(Blocks),
}

// Group accepted, non-overlapping matches by their original start block.
// Each block spans its first match's start through its last match's end.
// Replaying from an accepted start preserves the global matching phase,
// including when a match crosses several blocks or expands under NFKD.
#[derive(Default)]
struct Blocks(Vec<Range<usize>>);

impl Blocks {
    fn add(&mut self, range: Range<usize>) -> Result<(), Error> {
        if let Some(last) = self.0.last_mut()
            && last.start / BLOCK == range.start / BLOCK
        {
            last.end = range.end;
        } else if self.0.len() == engine::MAX_MATCHES {
            return Err(Error::Matches);
        } else {
            self.0.push(range);
        }
        Ok(())
    }

    fn window(&self, block: usize) -> Range<usize> {
        let start = (block * BLOCK).saturating_sub(32 * 1024);
        let end = start.saturating_add(128 * 1024);
        let first = self.0.partition_point(|r| r.end <= start);
        let past = self.0.partition_point(|r| r.start < end);
        if first == past {
            return 0..0;
        }
        self.0[first].start..self.0[past - 1].end
    }
}

pub(super) struct Preview {
    marks: RangeDecorationCollection,
    frame: RangeDecorationCollection,
    framed: bool,
    revision: Option<u64>,
    serial: u64,
    job: Option<Job>,
    ranges: Vec<Range<usize>>,
    painted: Option<usize>,
    error: Option<Error>,
    // When a literal query exceeds the bounded full-document index, fetch
    // only a neighborhood on demand. Navigation remains unrestricted.
    dense: Option<Blocks>,
}

impl Preview {
    pub(super) fn new(editor: &Entity<EditorState>, cx: &mut Cx) -> Self {
        Self {
            frame: editor.update(cx, |s, cx| {
                s.create_range_decorations_collection(vec![], cx)
            }),
            framed: false,
            marks: editor.update(cx, |s, cx| {
                s.create_range_decorations_collection(vec![], cx)
            }),
            revision: None,
            serial: 0,
            job: None,
            ranges: vec![],
            painted: None,
            error: None,
            dense: None,
        }
    }

    pub(super) fn frame(&mut self, span: Option<Range<usize>>, cx: &mut Cx) {
        if let Some(range) = span.filter(|r| !r.is_empty()) {
            let color = Hsla::from(rgb(0x1dbaca)).opacity(0.7);
            self.framed = true;
            self.frame
                .set(vec![RangeDecoration::new(range).with_color(color)], cx);
        } else if self.framed {
            // Clearing a decoration notifies the editor, whose observer can
            // immediately re-enter refresh_preview for the expired range.
            self.framed = false;
            self.frame.clear(cx);
        }
    }

    pub(super) fn reset(&mut self, cx: &mut Cx) {
        self.serial += 1;
        self.job = None;
        self.revision = None;
        self.painted = None;
        self.ranges = vec![];
        self.dense = None;
        self.error = None;
        self.marks.clear(cx);
    }

    pub(super) fn label(&self, current: Range<usize>, s: &Workspace) -> String {
        if self.revision.is_none() || self.dense.is_some() {
            return String::new();
        }
        if self.job.is_some() {
            return "…".into();
        }
        if let Some(e) = &self.error {
            return match e {
                Error::Matches => s.tr("匹配过多", "Too many"),
                _ => s.tr("查询无效", "Invalid query"),
            }
            .into();
        }
        if self.ranges.is_empty() {
            return s.tr("无匹配", "No results").into();
        }
        // Include zero-width regex matches in navigation and in the count.
        let index = self
            .ranges
            .binary_search_by_key(&current.start, |r| r.start)
            .ok()
            .filter(|&i| self.ranges[i] == current)
            .map_or(0, |i| i + 1);
        let total = self.ranges.len();
        if index == 0 {
            format!(
                "{total} {}",
                s.tr("处", if total == 1 { "match" } else { "matches" })
            )
        } else {
            format!("{index} / {total}")
        }
    }

    fn paint(&mut self, block: usize, cx: &mut Cx) {
        let anchor = block * BLOCK;
        let first = self.ranges.partition_point(|r| r.end < anchor);
        // Use the same translucent cyan on both surfaces. Cached marks
        // survive a theme change without invalidating the match index.
        let color = Hsla::from(rgb(0x1dbaca)).opacity(0.27);
        let marks = self.ranges[first.saturating_sub(BLOCK)..]
            .iter()
            .take_while(|r| r.start < anchor.saturating_add(128 * 1024))
            .take(MAX_MARKS)
            .filter(|r| !r.is_empty())
            .map(|r| {
                RangeDecoration::new(r.clone())
                    .with_style(RangeDecorationStyle::Fill)
                    .with_color(color)
            })
            .collect();
        self.painted = Some(block);
        self.marks.set(marks, cx);
    }
}

impl Workspace {
    pub(crate) fn refresh_preview(&mut self, cx: &mut Cx) {
        let Some(tab) = self.tabs.get_mut(self.layout.active) else {
            return;
        };
        let lang = tab.syntax();
        let Some(p) = tab.search.as_mut() else {
            return;
        };
        let state = tab.editor.read(cx);
        // F3 can run with the panel hidden. Invalidate its worker as soon as
        // the underlying edit, selection or composition invalidates the result.
        if p.running.as_ref().is_some_and(|job| {
            job.revision != tab.revision
                || state.is_composing()
                || state.selections() != job.selections
        }) {
            p.cancel();
            cx.notify();
        }
        if !p.open || p.line.is_some() {
            return;
        }
        if p.options.word {
            p.sync_words(WordRules::for_language(lang), cx);
        }
        let query = p.query.read(cx).value();
        let state = tab.editor.read(cx);
        if !state.is_composing() && p.expired(tab.revision, state.text()) {
            // A scoped edit can notify observers before its Change event.
            if p.scope.as_ref().is_some_and(|s| s.revision <= tab.revision) {
                p.preview.frame(None, cx);
            }
            if p.preview.revision.is_some() {
                p.preview.reset(cx);
            }
            return;
        }
        if query.is_empty() || query.len() > MAX_PATTERN || state.is_composing() || p.composing(cx)
        {
            if p.preview.revision.is_some() {
                p.preview.reset(cx);
            }
            return;
        }
        let block = state.text_bounds().map_or(state.cursor(), |b| {
            state.index_for_mouse_position(b.origin).0
        }) / BLOCK;
        let (id, revision) = (tab.id, tab.revision);
        let scope = p.span(state.text().len());
        let preview = &mut p.preview;
        if preview.revision == Some(revision) {
            if preview.job.is_some() || preview.painted == Some(block) {
                return;
            }
            if preview.dense.is_none() {
                preview.paint(block, cx);
                return;
            }
        } else {
            preview.reset(cx);
            preview.revision = Some(revision);
        }
        let serial = preview.serial;
        let page = preview.dense.as_ref().map(|index| index.window(block));
        let paging = page.is_some();
        let rope = tab.editor.read(cx).text().clone();
        let options = p.options;
        let stop = CancelOnDrop::default();
        let cancel = stop.0.clone();
        let task = cx.spawn(async move |weak, cx| {
            if !paging {
                cx.background_executor()
                    .timer(Duration::from_millis(65))
                    .await;
            }
            let result = cx
                .background_spawn(async move {
                    match_index(&rope, page.unwrap_or(scope), &query, options, || {
                        cancel.load(Ordering::Relaxed)
                    })
                })
                .await;
            let _ = weak.update(cx, |s, cx| {
                let Some(tab) = s
                    .tabs
                    .get_mut(s.layout.active)
                    .filter(|t| t.id == id && t.revision == revision)
                else {
                    return;
                };
                let Some(panel) = tab.search.as_mut().filter(|p| p.preview.serial == serial) else {
                    return;
                };
                if tab.editor.read(cx).is_composing() || panel.composing(cx) {
                    panel.preview.reset(cx);
                    return;
                }
                let preview = &mut panel.preview;
                preview.job = None;
                match result {
                    Err(Error::Cancelled) => return,
                    Err(error) => {
                        preview.dense = None;
                        preview.error = Some(error);
                    }
                    Ok(Index::Dense(index)) => preview.dense = Some(index),
                    Ok(Index::Full(ranges)) => {
                        preview.ranges = ranges;
                        if paging {
                            preview.paint(block, cx);
                        }
                    }
                }
                s.refresh_preview(cx);
                cx.notify();
            });
        });
        preview.job = Some(Job {
            _task: task,
            _stop: stop,
        });
    }
}

fn match_index(
    rope: &Rope,
    span: Range<usize>,
    query: &str,
    options: Options,
    cancelled: impl Fn() -> bool,
) -> Result<Index, Error> {
    let source = engine::Source::slice(rope, span).with_cancel(&cancelled);
    if !options.regex {
        let mut full = Some(Vec::new());
        let mut blocks = Blocks::default();
        source.preview_literals(query, options, |range| {
            if let Some(ranges) = &mut full {
                if ranges.len() < engine::MAX_MATCHES {
                    ranges.push(range.clone());
                } else {
                    full = None;
                }
            }
            blocks.add(range)
        })?;
        return Ok(match full {
            Some(ranges) => Index::Full(ranges),
            None => Index::Dense(blocks),
        });
    }
    let ranges = match engine::run_mapped(
        &source,
        query,
        "",
        &mut [],
        &mut [],
        Operation::Preview,
        options,
    )? {
        Some(Outcome::Select(ranges)) => ranges,
        _ => Vec::new(),
    };
    Ok(Index::Full(ranges))
}

#[cfg(all(test, feature = "ui-tests"))]
impl Panel {
    pub(crate) fn preview_ranges(&self, cx: &App) -> Vec<std::ops::Range<usize>> {
        self.preview.marks.get_ranges(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::{BLOCK, Blocks, Error, Index, Options, Range, Rope, WordRules, match_index};

    fn match_ranges(
        rope: &Rope,
        span: Range<usize>,
        query: &str,
        options: Options,
    ) -> Vec<Range<usize>> {
        let Index::Full(ranges) = match_index(rope, span, query, options, || false).unwrap() else {
            panic!("expected a bounded set of ranges");
        };
        ranges
    }

    #[test]
    fn dense_preview_replays_the_replace_all_phase() {
        let body = "a".repeat(36_867) + "\n" + &"aaa\n".repeat(200_001);
        let rope = Rope::from(body.as_str());
        let options = Options::default();
        let index = match_index(&rope, 0..rope.len(), "aaa", options, || false).unwrap();
        let Index::Dense(blocks) = index else {
            panic!("expected a sparse index");
        };
        assert!(blocks.0.len() <= rope.len().div_ceil(BLOCK));
        // A raw 32 KiB lookbehind at block 9 starts at byte 4096, one byte
        // out of phase. Byte 36864 must be the start of the last triple.
        let page = match_ranges(&rope, blocks.window(9), "aaa", options);
        assert!(page.contains(&(36_864..36_867)));
        for hit in page {
            assert_eq!(hit.len(), 3);
            if hit.start < 36_867 {
                assert_eq!(hit.start % 3, 0);
            } else {
                assert_eq!((hit.start - 36_868) % 4, 0);
            }
        }
    }

    #[test]
    fn dense_scoped_words_keep_original_offsets_and_outside_neighbors() {
        let unit = "$ﬁ ﬁ ＦＩ ﬁ$ ";
        let body = unit.repeat(100_001);
        let rope = Rope::from(body.as_str());
        let options = Options {
            word: true,
            words: WordRules::JavaScript,
            ..Default::default()
        };
        let scope = 1..body.len() - 2;
        let index = match_index(&rope, scope, "fi", options, || false).unwrap();
        let Index::Dense(blocks) = index else {
            panic!("expected a sparse index");
        };
        for block in [0, 53, body.len() / BLOCK] {
            let window = blocks.window(block);
            let ranges = match_ranges(&rope, window.clone(), "fi", options);
            let expected: Vec<_> = (0..100_001)
                .flat_map(|n| {
                    let base = n * unit.len();
                    [base + 5..base + 8, base + 9..base + 15]
                })
                .filter(|r| window.contains(&r.start))
                .collect();
            assert_eq!(ranges, expected);
            assert!(!ranges.is_empty());
        }
    }

    #[test]
    fn sparse_window_skips_empty_gaps_and_keeps_crossing_matches() {
        let mut blocks = Blocks::default();
        blocks.add(1..2).unwrap();
        blocks.add(2_000_000..2_050_000).unwrap();
        assert!(blocks.window(100).is_empty());
        assert_eq!(blocks.window(500), 2_000_000..2_050_000);
    }

    #[test]
    fn cancelled_literal_preview_discards_partial_hits_and_can_stop_without_hits() {
        let rope = Rope::from("a".repeat(32 * BLOCK).as_str());
        for query in ["a", "missing"] {
            let checks = std::cell::Cell::new(0);
            let result = match_index(&rope, 0..rope.len(), query, Options::default(), || {
                checks.set(checks.get() + 1);
                checks.get() == 3
            });
            assert_eq!(checks.get(), 3);
            assert!(matches!(result, Err(Error::Cancelled)));
        }
    }

    #[test]
    fn clipped_word_preview_respects_both_neighbors() {
        let text = Rope::from("$foo foo foo中");
        let options = Options {
            word: true,
            words: WordRules::JavaScript,
            ..Default::default()
        };
        assert_eq!(match_ranges(&text, 1..12, "foo", options), vec![5..8]);
        assert_eq!(match_ranges(&text, 0..12, "foo", options), vec![5..8]);
        assert_eq!(
            match_ranges(&text, 1..text.len(), "foo", options),
            vec![5..8]
        );
        assert_eq!(
            match_ranges(&text, 1..12, "foo", Options::default()),
            vec![1..4, 5..8, 9..12]
        );
        let regex = Options {
            regex: true,
            ..options
        };
        assert_eq!(match_ranges(&text, 1..12, "(foo)", regex), vec![5..8]);
        assert_eq!(match_ranges(&text, 1..12, "^|$", regex), vec![1..1, 12..12]);
    }
}
