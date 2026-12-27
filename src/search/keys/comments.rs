//! Comment ranges can span full lines. Only delimiters move the original
//! selections, whose order, direction and caret positions stay independent.
use super::*;
use crate::menus::CommentStyle;
use component::WindowExt;
use edits::{Changes, Prepared};
use engine::Map;

#[cfg(all(test, feature = "ui-tests"))]
mod ui_tests;

const FOREGROUND: usize = 64 * 1024;

pub(super) struct Pending {
    pub(super) selections: Selections,
    serial: u64,
    _stop: CancelOnDrop,
    _task: Task<()>,
    _blur: Subscription,
}

impl Workspace {
    pub(crate) fn transform_comments(
        &mut self,
        by_line: bool,
        style: CommentStyle,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        let tab = &mut self.tabs[self.layout.active];
        tab.commands.cancel_comments();
        tab.commands.cancel_occurrences();
        tab.transform_request += 1;
        let state = tab.editor.read(cx);
        let selections = state.selections();
        let ranges = comment_ranges(state.text(), &selections, by_line);
        // Include complete lines and gaps that Kit may need in a single edit.
        let large = ranges
            .first()
            .zip(ranges.last())
            .is_some_and(|(a, b)| b.end - a.start > FOREGROUND);
        let prepare = move |text: &Rope, mut selected: Selections, stop: &AtomicBool| {
            let changes = toggle(text, &mut selected, ranges, by_line, style, stop)?;
            Some((
                changes.prepare(text, || stop.load(Ordering::Relaxed)),
                selected,
            ))
        };
        if !large {
            let edit = prepare(state.text(), selections, &AtomicBool::new(false));
            return self.apply_comments(edit, w, cx);
        }

        tab.commands.observe(tab.revision, state);
        let (id, revision, serial) = (tab.id, tab.revision, tab.transform_request);
        let (discard, language) = (tab.discard_generation, tab.syntax());
        let path = tab.doc.path.clone();
        let text = state.text().clone();
        // Toggle Comment is a workspace shortcut. Preserve the initiating
        // focus (including Find) just as the synchronous command does.
        let Some(focus) = w.focused(cx) else {
            return;
        };
        let blur = cx.on_blur(&focus, w, move |s, _, _| {
            if let Some(tab) = s.tabs.iter_mut().find(|t| t.id == id) {
                tab.commands.cancel_comments();
            }
        });
        let stop = CancelOnDrop::default();
        let cancelled = stop.0.clone();
        let source = selections.clone();
        let task = cx.spawn_in(w, async move |weak, cx| {
            let edit = cx
                .background_spawn(async move { prepare(&text, source, &cancelled) })
                .await;
            let _ = weak.update_in(cx, |s, w, cx| {
                let Some(index) = s.tabs.iter().position(|t| t.id == id) else {
                    return;
                };
                let tab = &mut s.tabs[index];
                let Some(job) = tab.commands.comments.take_if(|j| j.serial == serial) else {
                    return;
                };
                if index != s.layout.active
                    || tab.transform_request != serial
                    || tab.revision != revision
                    || tab.discard_generation != discard
                    || tab.syntax() != language
                    || tab.doc.path != path
                    || tab.placeholder()
                    || !tab.editor.read(cx).is_editable()
                    || tab.editor.read(cx).selections() != job.selections
                    || !focus.is_focused(w)
                    || s.loading
                    || s.native_dialog
                    || s.file_action
                    || s.explore.visible()
                    || s.navigator.is_some()
                    || s.composing(cx)
                    || w.has_active_dialog(cx)
                {
                    return;
                }
                s.apply_comments(edit, w, cx);
            });
        });
        tab.commands.comments = Some(Pending {
            selections,
            serial,
            _stop: stop,
            _task: task,
            _blur: blur,
        });
    }

    fn apply_comments(
        &mut self,
        edit: Option<(Prepared, Selections)>,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        let Some((changes, selections)) = edit else {
            return self.warn(
                self.tr(
                    "选区含冲突的注释标记，已保留原文。",
                    "Conflicting comment delimiters. Text left unchanged.",
                )
                .into(),
                cx,
            );
        };
        self.tabs[self.layout.active]
            .editor
            .update(cx, |s, cx| changes.apply(s, selections, w, cx));
    }
}

fn comment_ranges(text: &Rope, selections: &Selections, by_line: bool) -> Vec<Range<usize>> {
    let mut ranges: Vec<_> = selections
        .iter()
        .map(|(range, _)| {
            if !by_line {
                return range.clone();
            }
            let (first, last) = rows(text, range);
            text.line_start_offset(first)..text.line_end_offset(last)
        })
        .collect();
    ranges.sort_unstable_by_key(|r| r.start);
    // Coalesce shared rows, keeping adjacent selections independent.
    ranges.dedup_by(|next, prev| {
        if next.start > prev.end {
            return false;
        }
        prev.end = prev.end.max(next.end);
        true
    });
    ranges
}

fn toggle(
    text: &Rope,
    selections: &mut Selections,
    ranges: Vec<Range<usize>>,
    by_line: bool,
    style: CommentStyle,
    stop: &AtomicBool,
) -> Option<Changes> {
    // An explicit empty block inserts both delimiters at one offset. Map
    // the caret after the first insertion so a second toggle finds the pair.
    let mut map = Map::new(
        selections,
        !by_line || matches!(style, CommentStyle::Line(_)),
    );
    let changes = match style {
        CommentStyle::Line(marker) => line_comments(text, ranges, marker, &mut map, stop)?,
        CommentStyle::Block(open, close) => {
            block_comments(text, ranges, by_line, open, close, &mut map, stop)?
        }
    };
    map.finish(selections);
    Some(changes)
}

fn read_block(text: &Rope, range: Range<usize>, stop: &AtomicBool) -> Option<String> {
    if stop.load(Ordering::Relaxed) {
        return None;
    }
    let mut value = String::with_capacity(range.len());
    for chunk in text.slice(range).chunks() {
        if stop.load(Ordering::Relaxed) {
            return None;
        }
        value.push_str(chunk);
    }
    Some(value)
}

fn line_comments(
    text: &Rope,
    ranges: Vec<Range<usize>>,
    marker: &str,
    map: &mut Map,
    stop: &AtomicBool,
) -> Option<Changes> {
    let mut groups = Vec::with_capacity(ranges.len());
    let mut remove = true;
    for range in ranges {
        let block = read_block(text, range.clone(), stop)?;
        let single = !block.contains('\n');
        let mut indent = usize::MAX;
        let mut marked = 0;
        // Toggle consistently across groups, but align markers within each
        // group at its least-indented nonblank line.
        for line in block.split('\n') {
            if stop.load(Ordering::Relaxed) {
                return None;
            }
            let body = line.trim_start();
            if !body.is_empty() {
                let prefix = &line[..line.len() - body.len()];
                indent = indent.min(prefix.chars().count());
            }
            if single || !body.is_empty() {
                remove &= body.starts_with(marker);
                marked += 1;
            }
        }
        groups.push((range, block, single, indent, marked));
    }
    let mut changes = Changes::default();
    for (range, block, single, indent, marked) in groups {
        let added = if remove {
            0
        } else {
            marked * (marker.len() + 1)
        };
        let mut out = String::with_capacity(block.len() + added);
        let base = changes.map(range.start);
        let mut source = range.start;
        for line in block.split('\n') {
            if stop.load(Ordering::Relaxed) {
                return None;
            }
            if source != range.start {
                out.push('\n');
            }
            let body = line.trim_start();
            if body.is_empty() && !single {
                out.push_str(line);
            } else if remove {
                let rest = &body[marker.len()..];
                let rest = rest.strip_prefix(' ').unwrap_or(rest);
                let start = line.len() - body.len();
                out.push_str(&line[..start]);
                let at = base + out.len();
                map.track(source + start..source + line.len() - rest.len(), at..at);
                out.push_str(rest);
            } else {
                let start = line
                    .char_indices()
                    .nth(indent)
                    .map_or(line.len(), |(i, _)| i);
                out.push_str(&line[..start]);
                let at = base + out.len();
                out.push_str(marker);
                out.push(' ');
                map.track(source + start..source + start, at..base + out.len());
                out.push_str(&line[start..]);
            }
            source += line.len() + 1;
        }
        if out != block {
            changes.push(range, out);
        }
    }
    Some(changes)
}

fn block_comments(
    text: &Rope,
    ranges: Vec<Range<usize>>,
    by_line: bool,
    open: &str,
    close: &str,
    map: &mut Map,
    stop: &AtomicBool,
) -> Option<Changes> {
    let prefix = format!("{open} ");
    let suffix = format!(" {close}");
    let mut changes = Changes::default();
    let mut previous = 0;
    let mut edit = |range: Range<usize>, value: &str| {
        if range.start < previous {
            return None;
        }
        previous = range.end;
        let start = changes.map(range.start);
        map.track(range.clone(), start..start + value.len());
        changes.push(range, value.to_owned());
        Some(())
    };
    for range in ranges {
        let block = read_block(text, range.clone(), stop)?;
        let inner = if by_line { block.trim_start() } else { &block };
        let start = range.end - inner.len();
        if let Some(body) = inner.strip_prefix(open).and_then(|s| s.strip_suffix(close)) {
            if body.contains(close) || body.contains(open) {
                return None;
            }
            let left = start + open.len() + usize::from(body.starts_with(' '));
            let right = range.end - close.len() - usize::from(body.ends_with(' '));
            edit(start..left, "")?;
            edit(right.max(left)..range.end, "")?;
        } else if inner.contains(close)
            || inner.contains(open)
            || (open == "<!--" && inner.contains("--"))
        {
            return None;
        } else if !by_line
            && text
                .chars_at(start)
                .reversed()
                .take(prefix.len())
                .eq(prefix.chars().rev())
            && text
                .chars_at(range.end)
                .take(suffix.len())
                .eq(suffix.chars())
        {
            // The preceding toggle left just the body selected.
            edit(start - prefix.len()..start, "")?;
            edit(range.end..range.end + suffix.len(), "")?;
        } else {
            edit(start..start, &prefix)?;
            edit(range.end..range.end, &suffix)?;
        }
    }
    Some(changes)
}

#[cfg(test)]
mod tests {
    use super::{AtomicBool, Changes, CommentStyle, CommentStyle::*, Rope, Selections};

    fn toggle(
        text: &Rope,
        selections: &mut Selections,
        by_line: bool,
        style: CommentStyle,
    ) -> Option<Changes> {
        let ranges = super::comment_ranges(text, selections, by_line);
        super::toggle(
            text,
            selections,
            ranges,
            by_line,
            style,
            &AtomicBool::new(false),
        )
    }

    #[test]
    fn cancelled_comment_work_never_maps_partial_selections() {
        let text = Rope::from("  中文\nabc\n");
        let mut selections = vec![(0..text.len(), true)];
        let original = selections.clone();
        for style in [Line("//"), Block("/*", "*/")] {
            let ranges = super::comment_ranges(&text, &selections, true);
            assert!(
                super::toggle(
                    &text,
                    &mut selections,
                    ranges,
                    true,
                    style,
                    &AtomicBool::new(true)
                )
                .is_none()
            );
            assert_eq!(selections, original);
        }
    }

    #[test]
    fn empty_block_caret_stays_inside_only_for_explicit_block_comments() {
        for (style, inside) in [(Block("/*", "*/"), 3), (Block("<!--", "-->"), 5)] {
            for by_line in [false, true] {
                let text = Rope::from("");
                let mut selections = vec![(0..0, false)];
                let commented = toggle(&text, &mut selections, by_line, style)
                    .unwrap()
                    .preview(&text)
                    .unwrap();
                let at = if by_line { 0 } else { inside };
                assert_eq!(selections, [(at..at, false)]);
                let restored = toggle(&commented, &mut selections, by_line, style)
                    .unwrap()
                    .preview(&commented)
                    .unwrap();
                assert_eq!(restored.len(), 0);
                assert_eq!(selections, [(0..0, false)]);
            }
        }
    }

    #[test]
    fn comment_roundtrip() {
        for style in [
            Line("//"),
            Line("#"),
            Block("/*", "*/"),
            Block("<!--", "-->"),
        ] {
            for doc in ["", "  中文", "  空白\n\t第二行\n", "fn main() {}"] {
                let text = Rope::from(doc);
                let mut selections = vec![(0..doc.len(), false)];
                let commented = toggle(&text, &mut selections, true, style)
                    .unwrap()
                    .preview(&text)
                    .unwrap();
                let restored = toggle(&commented, &mut selections, true, style)
                    .unwrap()
                    .preview(&commented)
                    .unwrap();
                assert_eq!(restored.to_string(), doc);
                assert_eq!(selections, vec![(0..doc.len(), false)]);
            }
        }
    }

    #[test]
    fn refuses_conflicting_block_delimiters() {
        for (doc, style) in [
            ("/* a */ b /* c */", Block("/*", "*/")),
            ("a --> b", Block("<!--", "-->")),
        ] {
            assert!(
                toggle(
                    &Rope::from(doc),
                    &mut vec![(0..doc.len(), false)],
                    true,
                    style
                )
                .is_none()
            );
        }
    }
}
