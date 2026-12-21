use super::*;
use unicode_segmentation::{GraphemeCursor, GraphemeIncomplete};

impl Workspace {
    pub(super) fn extend_page(&mut self, down: bool, cx: &mut Cx) {
        if self.composing(cx) {
            return;
        }
        self.tabs[self.layout.active].editor.update(cx, |s, cx| {
            let Some(height) = s.line_height().filter(|&h| h > px(0.)) else {
                return;
            };
            let page = ((s.input_bounds().size.height / height) as usize).max(1);
            let map = s.display_map();
            let text = s.text();
            let mut selections = s.selections();
            for (range, reversed) in &mut selections {
                let (anchor, head) = if *reversed {
                    (range.end, range.start)
                } else {
                    (range.start, range.end)
                };
                // Measure columns relative to the wrapped display row, not the
                // logical line. UTF-16 offsets use the Rope's indexed lengths.
                let row = map.offset_to_display_row(head, false);
                let target = if down {
                    row.saturating_add(page)
                } else {
                    row.saturating_sub(page)
                };
                let end = if down && target >= map.display_row_count() {
                    text.len()
                } else if !down && row < page {
                    0
                } else {
                    let column = text.offset_to_offset_utf16(head).saturating_sub(
                        text.offset_to_offset_utf16(map.display_row_column_to_offset(row, 0)),
                    );
                    let start = map.display_row_column_to_offset(target, 0);
                    let limit = map.display_row_column_to_offset(target, text.len());
                    let pos = text.offset_to_offset_utf16(start).saturating_add(column);
                    text.offset_utf16_to_offset(pos.min(text.offset_to_offset_utf16(limit)))
                };
                *range = anchor.min(end)..anchor.max(end);
                *reversed = end < anchor;
            }
            s.set_selections(selections, cx);
        });
    }

    pub(super) fn split_or_transpose(&mut self, transpose: bool, w: &mut Window, cx: &mut Cx) {
        if self.composing(cx) {
            return;
        }
        self.tabs[self.layout.active].editor.update(cx, |s, cx| {
            let text = s.text();
            let mut changes = edits::Changes::default();
            let mut selections = s.selections();
            let mut ordered: Vec<_> = selections.iter_mut().collect();
            ordered.sort_by_key(|(r, _)| r.start);
            let mut prev = 0;
            for (range, reversed) in ordered {
                let at = range.start;
                if transpose {
                    if range.start != range.end || at == 0 || at == text.len() {
                        continue;
                    }
                    let (Some(left), Some(right)) =
                        (boundary(text, at, false), boundary(text, at, true))
                    else {
                        return;
                    };
                    // A caret inside a grapheme must not split it, and the
                    // same cluster cannot be swapped twice in one edit.
                    if left < prev || boundary(text, left, true) != Some(at) {
                        return;
                    }
                    changes.push(
                        left..right,
                        format!("{}{}", text.slice(at..right), text.slice(left..at)),
                    );
                    *range = right..right;
                    prev = right;
                } else {
                    let caret = changes.map(at);
                    changes.push(range.clone(), "\n".to_owned());
                    *range = caret..caret;
                }
                *reversed = false;
            }
            changes.apply(s, selections, w, cx);
        });
    }
}

// Chunk boundaries need not be grapheme boundaries, in particular for
// combining marks and emoji joined by ZWJ.
fn boundary(text: &Rope, at: usize, forward: bool) -> Option<usize> {
    let mut cursor = GraphemeCursor::new(at, text.len(), true);
    let mut index = if forward { at } else { at.checked_sub(1)? };
    loop {
        let (chunk, start) = text.chunk(index);
        let result = if forward {
            cursor.next_boundary(chunk, start)
        } else {
            cursor.prev_boundary(chunk, start)
        };
        match result {
            Ok(boundary) => return boundary,
            Err(GraphemeIncomplete::PreContext(end)) => {
                let (context, offset) = text.chunk(end.checked_sub(1)?);
                cursor.provide_context(&context[..end - offset], offset);
            }
            Err(GraphemeIncomplete::PrevChunk) => index = start.checked_sub(1)?,
            Err(GraphemeIncomplete::NextChunk) => index = start + chunk.len(),
            Err(_) => return None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Rope, boundary};

    #[test]
    fn mac_transpose_boundaries_include_combining_marks_and_zwj_sequences() {
        let a = "e\u{301}";
        let b = "👩\u{200d}💻";
        let prefix = "中".repeat(1400);
        let text = Rope::from(format!("{prefix}{a}{b}!").as_str());
        let at = prefix.len() + a.len();
        assert_eq!(boundary(&text, at, false), Some(prefix.len()));
        assert_eq!(boundary(&text, at, true), Some(at + b.len()));
    }
}
