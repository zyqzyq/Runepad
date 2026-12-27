//! Whole-line operations. Build changes in source order and commit them as
//! one editor transaction. Selection offsets always refer to this revision.
use super::*;

const LINE_COPY: &str = "runepad.line-copy.v1";

#[derive(Default)]
pub(super) struct Changes {
    // Original span, replacement, replacement end in the edited document.
    edits: Vec<(Range<usize>, String, usize)>,
}

// Ready for one Kit transaction. Assemble distant, unequal edits against
// the same immutable revision that supplied their original byte offsets.
pub(super) enum Prepared {
    Empty,
    Multiple(Selections, String),
    Single(Range<usize>, String),
}

impl Changes {
    pub(super) fn map(&self, at: usize) -> usize {
        let n = self.edits.partition_point(|(r, _, _)| r.start <= at);
        if n == 0 {
            at
        } else {
            let (range, _, end) = &self.edits[n - 1];
            end + at.saturating_sub(range.end)
        }
    }

    pub(super) fn push(&mut self, range: Range<usize>, text: String) {
        debug_assert!(
            self.edits
                .last()
                .is_none_or(|(prev, _, _)| prev.end <= range.start)
        );
        let end = self.map(range.start) + text.len();
        self.edits.push((range, text, end));
    }

    // Short-lived copy-on-write parse input only, never an editable document.
    pub(super) fn preview(&self, text: &Rope) -> Option<Rope> {
        self.edits.first()?;
        let mut candidate = text.clone();
        for (range, part, _) in self.edits.iter().rev() {
            candidate.replace(range.clone(), part);
        }
        Some(candidate)
    }

    pub(super) fn apply(
        self,
        s: &mut EditorState,
        selections: Selections,
        w: &mut Window,
        cx: &mut Context<EditorState>,
    ) {
        self.prepare(s.text(), || false).apply(s, selections, w, cx);
    }

    pub(super) fn prepare(mut self, text: &Rope, stopped: impl Fn() -> bool) -> Prepared {
        if stopped() {
            return Prepared::Empty;
        }
        if self.edits.len() == 1
            && let Some((span, value, _)) = self.edits.pop()
        {
            return Prepared::Single(span, value);
        }
        let (Some(first), Some(last)) = (self.edits.first(), self.edits.last()) else {
            return Prepared::Empty;
        };
        if self.edits.len() <= engine::MAX_SELECTIONS
            && self
                .edits
                .windows(2)
                .all(|pair| pair[0].0.end < pair[1].0.start)
            && self.edits.iter().all(|(_, text, _)| *text == first.1)
        {
            // The public multi-cursor API applies identical edits atomically.
            // In particular, do not replace the text between distant carets.
            return Prepared::Multiple(
                self.edits
                    .iter()
                    .map(|(r, _, _)| (r.clone(), false))
                    .collect(),
                first.1.clone(),
            );
        }
        let span = first.0.start..last.0.end;
        let mut value = String::with_capacity(last.2 - span.start);
        let mut cursor = span.start;
        for (range, part, _) in self.edits {
            for chunk in text.slice(cursor..range.start).chunks() {
                if stopped() {
                    return Prepared::Empty;
                }
                value.push_str(chunk);
            }
            value.push_str(&part);
            cursor = range.end;
        }
        Prepared::Single(span, value)
    }
}

impl Prepared {
    pub(super) fn apply(
        self,
        s: &mut EditorState,
        selections: Selections,
        w: &mut Window,
        cx: &mut Context<EditorState>,
    ) {
        match self {
            Self::Empty => return,
            Self::Multiple(ranges, value) => {
                s.set_selections(ranges, cx);
                s.replace(value, w, cx);
            }
            Self::Single(span, value) if span.is_empty() => {
                // Use a silent atomic insertion to avoid pair completion.
                s.set_selected_range(span, cx);
                s.replace(value, w, cx);
            }
            Self::Single(span, value) => {
                // Do not temporarily select the span: Undo would restore
                // entire lines. Reassert the caret to end any typing transaction.
                let range = s.text().offset_to_offset_utf16(span.start)
                    ..s.text().offset_to_offset_utf16(span.end);
                s.set_selected_range_with_direction(
                    s.selected_range(),
                    s.is_selection_reversed(),
                    cx,
                );
                s.replace_text_in_range(Some(range), &value, w, cx);
            }
        }
        s.set_selections(selections, cx);
    }
}

struct Block {
    first: usize,
    last: usize,
    indices: Vec<usize>,
}

fn blocks(text: &Rope, selections: &Selections) -> Vec<Block> {
    let mut ordered: Vec<_> = selections
        .iter()
        .enumerate()
        .map(|(i, (range, _))| (rows(text, range), i))
        .collect();
    ordered.sort_unstable();
    let mut result: Vec<Block> = Vec::new();
    for ((first, last), index) in ordered {
        if let Some(prev) = result.last_mut()
            && first <= prev.last + 1
        {
            prev.last = prev.last.max(last);
            prev.indices.push(index);
        } else {
            result.push(Block {
                first,
                last,
                indices: vec![index],
            });
        }
    }
    result
}

pub(super) fn selected_rows(text: &Rope, selections: &Selections) -> impl Iterator<Item = usize> {
    blocks(text, selections)
        .into_iter()
        .flat_map(|b| b.first..=b.last)
}

fn caret_rows(text: &Rope, selections: &Selections) -> Vec<usize> {
    let mut rows: Vec<_> = selections
        .iter()
        .map(|(r, reversed)| {
            text.offset_to_point(if *reversed { r.start } else { r.end })
                .row
        })
        .collect();
    rows.sort_unstable();
    rows.dedup();
    rows
}

impl Workspace {
    pub(super) fn copy_line(&mut self, cut: bool, w: &mut Window, cx: &mut Cx) {
        let editor = &self.tabs[self.layout.active].editor;
        if !editor.focus_handle(cx).is_focused(w) || self.composing(cx) {
            return;
        }
        let state = editor.read(cx);
        let selections = state.selections();
        if selections.iter().any(|(r, _)| !r.is_empty()) {
            return;
        }
        let text = state.text();
        let lines = caret_rows(text, &selections)
            .into_iter()
            .map(|row| text.slice_line(row).to_string())
            .collect::<Vec<_>>()
            .join("\n");
        cx.write_to_clipboard(ClipboardItem::new_string_with_metadata(
            lines,
            LINE_COPY.into(),
        ));
        cx.stop_propagation();
        if cut {
            self.lines(Line::Delete, w, cx);
        }
    }

    pub(super) fn paste_line(&mut self, w: &mut Window, cx: &mut Cx) {
        let editor = &self.tabs[self.layout.active].editor;
        if !editor.focus_handle(cx).is_focused(w) || self.composing(cx) {
            return;
        }
        let state = editor.read(cx);
        let mut selections = state.selections();
        if selections.iter().any(|(r, _)| !r.is_empty()) {
            return self.markdown_link(w, cx);
        }
        let Some(clip) = cx
            .read_from_clipboard()
            .filter(|item| item.metadata().is_some_and(|m| m == LINE_COPY))
        else {
            return;
        };
        // A tagged empty string is a copied blank line. GPUI reports empty
        // plain text as None, but metadata() guarantees one string entry.
        let value = clip.text().unwrap_or_default();
        cx.stop_propagation();
        let value = value.replace("\r\n", "\n").replace('\r', "\n");
        let text = editor.read(cx).text();
        let rows = caret_rows(text, &selections);
        let distribute = value.split('\n').count() == rows.len();
        if !distribute
            && rows.len() > 1
            && (value.len() + 1).saturating_mul(rows.len()) > 32 * LARGE
        {
            return self.warn(
                self.tr("粘贴内容超过 32 MiB。", "Paste exceeds 32 MiB.")
                    .into(),
                cx,
            );
        }
        let mut lines = value.split('\n');
        let mut changes = Changes::default();
        for row in rows {
            let at = text.line_start_offset(row);
            let content = if distribute {
                lines.next().unwrap_or_default()
            } else {
                &value
            };
            changes.push(at..at, format!("{content}\n"));
        }
        for (range, _) in &mut selections {
            let at = changes.map(range.start);
            *range = at..at;
        }
        editor.update(cx, |s, cx| changes.apply(s, selections, w, cx));
    }

    pub(super) fn lines(&mut self, command: Line, w: &mut Window, cx: &mut Cx) {
        if self.composing(cx) {
            return;
        }
        self.tabs[self.layout.active].editor.update(cx, |s, cx| {
            let text = s.text();
            let mut selections = s.selections();
            let mut changes = Changes::default();
            if matches!(command, Line::Blank) {
                let mut carets = vec![];
                for row in caret_rows(text, &selections) {
                    let at = text.line_end_offset(row);
                    let indent: String = text
                        .slice_line(row)
                        .chars()
                        .take_while(|c| matches!(c, ' ' | '\t'))
                        .collect();
                    changes.push(at..at, format!("\n{indent}"));
                    let end = changes.map(at);
                    carets.push((end..end, false));
                }
                changes.apply(s, carets, w, cx);
                return;
            }
            let blocks = blocks(text, &selections);
            if matches!(command, Line::Select | Line::Delete) {
                let ranges = blocks
                    .into_iter()
                    .map(|b| {
                        let mut start = text.line_start_offset(b.first);
                        let end = text.line_start_offset(b.last + 1);
                        if matches!(command, Line::Delete) && b.last + 1 == text.lines_len() {
                            start = start.saturating_sub(1);
                        }
                        (start..end, false)
                    })
                    .collect();
                s.set_selections(ranges, cx);
                if matches!(command, Line::Delete) {
                    s.replace("", w, cx);
                }
                return;
            }
            for Block {
                first,
                last,
                indices,
            } in blocks
            {
                let start = text.line_start_offset(first);
                let end = text.line_end_offset(last);
                let new_start = match command {
                    Line::Up if first > 0 => {
                        let from = text.line_start_offset(first - 1);
                        changes.push(
                            from..end,
                            format!("{}\n{}", text.slice(start..end), text.slice_line(first - 1)),
                        );
                        from
                    }
                    Line::Down if last + 1 < text.lines_len() => {
                        let to = text.line_end_offset(last + 1);
                        changes.push(
                            start..to,
                            format!("{}\n{}", text.slice_line(last + 1), text.slice(start..end)),
                        );
                        start + text.line_len(last + 1) + 1
                    }
                    Line::CopyUp | Line::CopyDown => {
                        let top = changes.map(start);
                        let value = format!("\n{}", text.slice(start..end));
                        let offset = if matches!(command, Line::CopyUp) {
                            0
                        } else {
                            value.len()
                        };
                        changes.push(end..end, value);
                        top + offset
                    }
                    _ => continue,
                };
                for i in indices {
                    let range = &mut selections[i].0;
                    *range = new_start + (range.start - start)..new_start + (range.end - start);
                }
            }
            changes.apply(s, selections, w, cx);
        });
    }
}
