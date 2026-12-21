//! Regex decorations are independent of the editor selection and undo history.
use super::*;
use input::{RangeDecoration, RangeDecorationCollection, RangeDecorationStyle};

pub(super) struct Preview {
    marks: RangeDecorationCollection,
    // An edit, a query change or a scroll outside the cached region invalidates
    // the pending job. Even a completed task may have a queued UI callback.
    key: Option<(u64, usize)>,
    serial: u64,
    job: Option<Task<()>>,
}

impl Preview {
    pub(super) fn new(editor: &Entity<EditorState>, cx: &mut Cx) -> Self {
        Self {
            marks: editor.update(cx, |s, cx| {
                s.create_range_decorations_collection(vec![], cx)
            }),
            key: None,
            serial: 0,
            job: None,
        }
    }

    pub(super) fn reset(&mut self, cx: &mut Cx) {
        self.serial += 1;
        self.job = None;
        self.key = None;
        self.marks.clear(cx);
    }
}

impl Workspace {
    pub(crate) fn refresh_preview(&mut self, cx: &mut Cx) {
        let Some(tab) = self.tabs.get_mut(self.layout.active) else {
            return;
        };
        let Some(p) = tab
            .search
            .as_mut()
            .filter(|p| p.open && p.custom_preview(cx) && p.line.is_none())
        else {
            return;
        };
        let query = p.query.read(cx).value();
        let state = tab.editor.read(cx);
        if query.is_empty() || query.len() > MAX_PATTERN || state.is_composing() || p.composing(cx)
        {
            if p.preview.key.is_some() {
                p.preview.reset(cx);
            }
            return;
        }
        // Anchor a bounded interval near the viewport, with overlap for
        // multiline matches and lookarounds, including on very long lines.
        const BLOCK: usize = 32 * 1024;
        let text = state.text();
        let block = if text.len() <= BLOCK * 4 {
            0
        } else {
            state.text_bounds().map_or(state.cursor(), |b| {
                state.index_for_mouse_position(b.origin).0
            }) / BLOCK
        };
        let (id, revision) = (tab.id, tab.revision);
        if p.preview.key == Some((revision, block)) {
            return;
        }
        let rope = text.clone();
        let options = p.options;
        p.preview.reset(cx);
        p.preview.key = Some((revision, block));
        let serial = p.preview.serial;
        let wait = cx.background_executor().timer(Duration::from_millis(65));
        p.preview.job = Some(cx.spawn(async move |weak, cx| {
            wait.await;
            let ranges = cx
                .background_spawn(async move {
                    let mut start = block.saturating_sub(1) * BLOCK;
                    let mut end = (start + 4 * BLOCK).min(rope.len());
                    while start > 0 && !rope.is_char_boundary(start) {
                        start -= 1;
                    }
                    while end < rope.len() && !rope.is_char_boundary(end) {
                        end += 1;
                    }
                    let slice = rope.slice(start..end).to_string();
                    let Ok(Some(Outcome::Select(matches))) =
                        engine::run(&slice, &query, "", 0..0, Operation::Preview, options)
                    else {
                        return vec![];
                    };
                    matches
                        .into_iter()
                        .filter_map(|m| {
                            // A clipped edge can look like a false ^ or $.
                            if (start > 0 && m.start == 0)
                                || (end < rope.len() && m.end == slice.len())
                            {
                                return None;
                            }
                            Some(start + m.start..start + m.end)
                        })
                        .collect::<Vec<_>>()
                })
                .await;
            let _ = weak.update(cx, |s, cx| {
                let Some(tab) = s
                    .tabs
                    .get(s.layout.active)
                    .filter(|t| t.id == id && t.revision == revision)
                else {
                    return;
                };
                let Some(panel) = tab.search.as_ref().filter(|p| p.preview.serial == serial) else {
                    return;
                };
                if s.composing(cx) {
                    return;
                }
                let color = cx.theme().primary.opacity(0.24);
                let marks = ranges
                    .into_iter()
                    .map(|range| {
                        RangeDecoration::new(range)
                            .with_style(RangeDecorationStyle::Fill)
                            .with_color(color)
                    })
                    .collect();
                panel.preview.marks.set(marks, cx);
            });
        }));
    }
}

#[cfg(all(test, feature = "ui-tests"))]
impl Panel {
    pub(crate) fn preview_ranges(&self, cx: &App) -> Vec<std::ops::Range<usize>> {
        self.preview.marks.get_ranges(cx)
    }
}
