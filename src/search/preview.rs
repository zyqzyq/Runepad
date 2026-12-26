//! A query is evaluated on one immutable revision. Cache only its byte ranges.
//! Moving the caret or the viewport never searches the full document again.
use super::*;
use input::{RangeDecoration, RangeDecorationCollection, RangeDecorationStyle};
use std::ops::Range;

const BLOCK: usize = 4096;
const MAX_MARKS: usize = 16_384;
pub(super) struct Preview {
    marks: RangeDecorationCollection,
    revision: Option<u64>,
    serial: u64,
    job: Option<Task<()>>,
    ranges: Vec<Range<usize>>,
    painted: Option<usize>,
    error: Option<Error>,
    // When a literal query exceeds the bounded full-document index, fetch
    // only a neighborhood on demand. Navigation remains unrestricted.
    dense: bool,
}

impl Preview {
    pub(super) fn new(editor: &Entity<EditorState>, cx: &mut Cx) -> Self {
        Self {
            marks: editor.update(cx, |s, cx| {
                s.create_range_decorations_collection(vec![], cx)
            }),
            revision: None,
            serial: 0,
            job: None,
            ranges: vec![],
            painted: None,
            error: None,
            dense: false,
        }
    }

    pub(super) fn reset(&mut self, cx: &mut Cx) {
        self.serial += 1;
        self.job = None;
        self.revision = None;
        self.painted = None;
        self.ranges = vec![];
        self.dense = false;
        self.error = None;
        self.marks.clear(cx);
    }

    pub(super) fn label(&self, current: Range<usize>, s: &Workspace) -> String {
        if self.revision.is_none() || self.dense {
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
        let Some(p) = tab.search.as_mut().filter(|p| p.open && p.line.is_none()) else {
            return;
        };
        if p.options.word {
            p.sync_words(WordRules::for_language(lang), cx);
        }
        let query = p.query.read(cx).value();
        let state = tab.editor.read(cx);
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
        let preview = &mut p.preview;
        if preview.revision == Some(revision) {
            if preview.job.is_some() || preview.painted == Some(block) {
                return;
            }
            if !preview.dense {
                preview.paint(block, cx);
                return;
            }
        } else {
            preview.reset(cx);
            preview.revision = Some(revision);
        }
        let serial = preview.serial;
        let dense = preview.dense;
        let rope = tab.editor.read(cx).text().clone();
        let options = p.options;
        let wait = cx.background_executor().timer(Duration::from_millis(65));
        preview.job = Some(cx.spawn(async move |weak, cx| {
            wait.await;
            let result = cx
                .background_spawn(async move {
                    let span = if dense {
                        let start =
                            rope.floor_char_boundary((block * BLOCK).saturating_sub(32 * 1024));
                        let end = rope.ceil_char_boundary((start + 128 * 1024).min(rope.len()));
                        start..end
                    } else {
                        0..rope.len()
                    };
                    match_ranges(&rope, span, &query, options)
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
                    Err(Error::Matches) if !options.regex && !dense => preview.dense = true,
                    Err(error) => preview.error = Some(error),
                    Ok(ranges) => {
                        preview.ranges = ranges;
                        if dense {
                            preview.paint(block, cx);
                        }
                    }
                }
                s.refresh_preview(cx);
                cx.notify();
            });
        }));
    }
}

fn match_ranges(
    rope: &Rope,
    span: Range<usize>,
    query: &str,
    options: Options,
) -> Result<Vec<Range<usize>>, Error> {
    let text = rope.slice(span.clone()).to_string();
    let Some(Outcome::Select(mut ranges)) =
        engine::run(&text, query, "", 0..0, Operation::Preview, options)?
    else {
        return Ok(Vec::new());
    };
    if span.start != 0 || span.end != rope.len() {
        // A dense literal preview may start or end inside an identifier.
        // Check both edges against the original snapshot, not the cut string.
        let boundary = |at| {
            !options.word
                || options
                    .words
                    .boundary(rope.chars_at(at).prev(), rope.chars_at(at).next())
        };
        let left = boundary(span.start);
        let right = boundary(span.end);
        ranges.retain_mut(|r| {
            r.start += span.start;
            r.end += span.start;
            (left || r.start != span.start) && (right || r.end != span.end)
        });
    }
    Ok(ranges)
}

#[cfg(all(test, feature = "ui-tests"))]
impl Panel {
    pub(crate) fn preview_ranges(&self, cx: &App) -> Vec<std::ops::Range<usize>> {
        self.preview.marks.get_ranges(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::{Options, Rope, WordRules, match_ranges};

    #[test]
    fn clipped_word_preview_respects_both_neighbors() {
        let text = Rope::from("$foo foo foo中");
        let options = Options {
            word: true,
            words: WordRules::JavaScript,
            ..Default::default()
        };
        assert_eq!(
            match_ranges(&text, 1..12, "foo", options).unwrap(),
            vec![5..8]
        );
        assert_eq!(
            match_ranges(&text, 0..12, "foo", options).unwrap(),
            vec![5..8]
        );
        assert_eq!(
            match_ranges(&text, 1..text.len(), "foo", options).unwrap(),
            vec![5..8]
        );
        assert_eq!(
            match_ranges(&text, 1..12, "foo", Options::default()).unwrap(),
            vec![1..4, 5..8, 9..12]
        );
    }
}
