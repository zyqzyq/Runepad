//! Diff against the last saved Rope. Store ranges, never a second working text.
use super::*;
#[cfg(test)]
mod tests;
use component::{
    Sizable, WindowExt,
    button::{Button, ButtonVariants},
    h_flex,
    input::RopeExt,
    v_flex,
};
use similar::{DiffTag, TextDiff};
use std::{cell::RefCell, ops::Range, rc::Rc};

#[derive(Debug, PartialEq, Eq)]
struct Hunk {
    before: Range<usize>,
    now: Range<usize>,
    rows: Range<usize>,
}
impl Hunk {
    fn color(&self) -> Hsla {
        rgb(if self.before.is_empty() {
            0x28a168
        } else if self.now.is_empty() {
            0xdb5356
        } else {
            0xd39828
        })
        .into()
    }
}

// Catch pathological numbers of tiny lines even below the byte limit.
const MAX_LINES: usize = 60_000;
const MAX_HUNKS: usize = 4096;
fn compute(old: &str, new: &str) -> Option<Vec<Hunk>> {
    if [old, new]
        .iter()
        .any(|s| s.len() >= LARGE || s.split('\n').take(MAX_LINES + 1).count() > MAX_LINES)
    {
        return None;
    }
    let diff = TextDiff::configure()
        .timeout(Duration::from_millis(90))
        .diff_lines(old, new);
    let (mut a, mut b) = (0, 0);
    let mut hunks = Vec::<Hunk>::new();
    let mut join = false;
    let last = new.as_bytes().iter().filter(|b| **b == b'\n').count();
    for op in diff.ops() {
        let left = op.old_range();
        let right = op.new_range();
        let old_end = a + diff.old_slices()[left]
            .iter()
            .map(|s| s.len())
            .sum::<usize>();
        let new_end = b + diff.new_slices()[right.clone()]
            .iter()
            .map(|s| s.len())
            .sum::<usize>();
        if op.tag() == DiffTag::Equal {
            join = false;
        } else {
            // A pure deletion is anchored before the next line, or at EOF.
            let row = right.start.min(last);
            let end = right.end.max(row + 1);
            if join && let Some(h) = hunks.last_mut() {
                h.before.end = old_end;
                h.now.end = new_end;
                h.rows.end = end;
            } else {
                if hunks.len() == MAX_HUNKS {
                    return None;
                }
                hunks.push(Hunk {
                    before: a..old_end,
                    now: b..new_end,
                    rows: row..end,
                });
            }
            join = true;
        }
        (a, b) = (old_end, new_end);
    }
    Some(hunks)
}

#[derive(Default)]
pub(super) struct Marks {
    revision: Option<u64>,
    job: Option<Task<()>>,
    hunks: Arc<Vec<Hunk>>,
    selected: Option<usize>,
    limited: bool,
}

impl Tab {
    fn can_mark(&self, cx: &App) -> bool {
        self.dirty
            && !self.placeholder()
            && !self.doc.large_on_disk
            && self.baseline.as_ref().is_some_and(|s| s.len() < LARGE)
            && self.editor.read(cx).text().len() < LARGE
    }
}

impl Workspace {
    pub(super) fn refresh_changes(&mut self, cx: &mut Cx) {
        let Some(t) = self.tabs.get_mut(self.layout.active) else {
            return;
        };
        if !t.can_mark(cx) {
            if t.changes.revision.is_some() {
                t.changes = Marks::default();
            }
            return;
        }
        if t.changes.revision == Some(t.revision) || t.editor.read(cx).is_composing() {
            return;
        }
        let Some(before) = t.baseline.clone() else {
            return;
        };
        let current = t.editor.read(cx).text().clone();
        let (id, rev) = (t.id, t.revision);
        let work = cx.spawn(async move |weak, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(320))
                .await;
            let hunks = cx
                .background_spawn(async move { compute(&before.to_string(), &current.to_string()) })
                .await;
            let _ = weak.update(cx, |s, cx| {
                if let Some(tab) = s.tabs.iter_mut().find(|t| {
                    t.id == id
                        && t.revision == rev
                        && t.changes.revision == Some(rev)
                        && t.can_mark(cx)
                }) {
                    tab.changes.job = None;
                    tab.changes.limited = hunks.is_none();
                    tab.changes.hunks = Arc::new(hunks.unwrap_or_default());
                    cx.notify();
                }
            });
        });
        t.changes = Marks {
            revision: Some(rev),
            job: Some(work),
            ..Default::default()
        };
    }

    fn editing_changes(&self, w: &mut Window, cx: &mut Cx) -> bool {
        !self.loading
            && !self.native_dialog
            && !self.composing(cx)
            && self.navigator.is_none()
            && !self.explore.visible()
            && !w.has_active_dialog(cx)
    }

    pub(super) fn step_change(&mut self, next: bool, w: &mut Window, cx: &mut Cx) {
        if !self.editing_changes(w, cx) {
            return;
        }
        let Some(t) = self.tabs.get(self.layout.active) else {
            return;
        };
        let m = &t.changes;
        if m.job.is_some() {
            self.warn(
                self.tr(
                    "正在计算改动，请稍后重试。",
                    "Calculating changes. Try again shortly.",
                )
                .into(),
                cx,
            );
            return;
        }
        if m.hunks.is_empty() {
            if t.dirty && t.doc.path.is_some() && (m.limited || !t.can_mark(cx)) {
                self.show_preview(previewer::Kind::Disk, w, cx);
            } else {
                self.warn(
                    self.tr("没有可定位的文本改动。", "No text changes to show.")
                        .into(),
                    cx,
                );
            }
            return;
        }
        let editor = t.editor.read(cx);
        let row = editor.text().offset_to_point(editor.cursor()).row;
        let count = m.hunks.len();
        let index = if let Some(i) = m.selected {
            (i + if next { 1 } else { count - 1 }) % count
        } else if next {
            m.hunks.partition_point(|h| h.rows.end <= row) % count
        } else {
            (m.hunks.partition_point(|h| h.rows.start <= row) + count - 1) % count
        };
        self.show_change(t.id, t.revision, index, w, cx);
    }

    fn show_change(&mut self, id: usize, revision: u64, index: usize, w: &mut Window, cx: &mut Cx) {
        if !self.editing_changes(w, cx) {
            return;
        }
        let Some(t) = self.tabs.get_mut(self.layout.active).filter(|t| {
            t.id == id
                && t.revision == revision
                && t.changes.revision == Some(revision)
                && t.can_mark(cx)
        }) else {
            return;
        };
        let Some(h) = t.changes.hunks.get(index) else {
            return;
        };
        let row = h.rows.start;
        t.changes.selected = Some(index);
        t.editor.update(cx, |s, cx| {
            let position = Position::new(row as u32, 0);
            s.unfold_at(position, cx);
            s.set_cursor_position(position, w, cx);
            s.focus_handle(cx).focus(w, cx);
        });
        self.notice = None;
        cx.notify();
    }

    fn apply_change(&mut self, key: (usize, u64, usize), copy: bool, w: &mut Window, cx: &mut Cx) {
        if !self.editing_changes(w, cx) {
            return;
        }
        let (id, revision, index) = key;
        let Some(t) = self.tabs.get_mut(self.layout.active).filter(|t| {
            t.id == id
                && t.revision == revision
                && t.changes.revision == Some(revision)
                && t.changes.selected == Some(index)
                && t.can_mark(cx)
        }) else {
            return;
        };
        let (Some(h), Some(base)) = (t.changes.hunks.get(index), t.baseline.as_ref()) else {
            return;
        };
        let value = base.slice(h.before.clone()).to_string();
        if copy {
            if !value.is_empty() {
                cx.write_to_clipboard(ClipboardItem::new_string(value));
            }
            return;
        }
        if t.saving || !t.editor.read(cx).is_editable() {
            return;
        }
        let range = h.now.clone();
        t.changes.selected = None;
        t.editor.update(cx, |state, cx| {
            // Atomic replacement and a single selection. Extra carets must
            // never cause the old block to be inserted at other locations.
            state.set_selections(vec![(range, false)], cx);
            state.replace(value, w, cx);
            state.focus_handle(cx).focus(w, cx);
        });
        cx.notify();
    }

    pub(super) fn change_details(&self, cx: &mut Cx) -> Option<AnyElement> {
        let tab = self.tabs.get(self.layout.active)?;
        let index = tab.changes.selected?;
        let h = tab.changes.hunks.get(index)?;
        if tab.changes.revision != Some(tab.revision) || !tab.can_mark(cx) {
            return None;
        }
        let key = (tab.id, tab.revision, index);
        let base = tab.baseline.as_ref()?;
        let end = base.floor_char_boundary(h.before.end.min(h.before.start + 2048));
        let mut old = base.slice(h.before.start..end).to_string();
        if end < h.before.end {
            old.push('…');
        }
        let label = if h.before.is_empty() {
            self.tr("新增", "Added")
        } else if h.now.is_empty() {
            self.tr("已删除", "Deleted")
        } else {
            self.tr("已修改", "Modified")
        };
        let p = ui::Palette::new(cx);
        let mut row = h_flex()
            .w_full()
            .flex_wrap()
            .gap_1()
            .child(div().text_color(h.color()).child(format!(
                "{} {}/{}",
                label,
                index + 1,
                tab.changes.hunks.len()
            )))
            .child(
                ui::tool(
                    "prev-change",
                    "chevron-up",
                    self.tr("上一处改动", "Previous change"),
                )
                .on_click(cx.listener(|s, _, w, cx| s.step_change(false, w, cx))),
            )
            .child(
                ui::tool(
                    "next-change",
                    "chevron-down",
                    self.tr("下一处改动", "Next change"),
                )
                .on_click(cx.listener(|s, _, w, cx| s.step_change(true, w, cx))),
            );
        if !old.is_empty() {
            row = row.child(
                ui::tool(
                    "copy-change",
                    "copy",
                    self.tr("复制完整原文", "Copy full original block"),
                )
                .on_click(cx.listener(move |s, _, w, cx| s.apply_change(key, true, w, cx))),
            );
        }
        row = row
            .child(
                Button::new("revert-change")
                    .small()
                    .compact()
                    .ghost()
                    .label(self.tr("还原此处", "Revert Block"))
                    .on_click(cx.listener(move |s, _, w, cx| s.apply_change(key, false, w, cx))),
            )
            .child(
                ui::tool("dismiss-change", "x", self.tr("收起改动", "Hide change")).on_click(
                    cx.listener(move |s, _, _, cx| {
                        if let Some(t) = s.tabs.get_mut(s.layout.active).filter(|t| t.id == key.0) {
                            t.changes.selected = None;
                            cx.notify();
                        }
                    }),
                ),
            );
        let mut panel = v_flex()
            .bg(p.strip)
            .w_full()
            .gap_1()
            .px_2()
            .py_1()
            .text_size(px(12.))
            .child(row);
        if !old.is_empty() {
            panel = panel.child(
                div()
                    .id("original-text")
                    .w_full()
                    .max_h(px(76.))
                    .overflow_scroll()
                    .font(ui_font(self.editor_font.clone()))
                    .child(old),
            );
        }
        Some(panel.into_any_element())
    }

    pub(super) fn change_rail(&self, cx: &mut Cx) -> Option<AnyElement> {
        let tab = self.tabs.get(self.layout.active)?;
        if tab.changes.hunks.is_empty()
            || tab.changes.revision != Some(tab.revision)
            || tab.editor.read(cx).is_composing()
        {
            return None;
        }
        let hunks = tab.changes.hunks.clone();
        let (id, revision) = (tab.id, tab.revision);
        let editor = tab.editor.clone();
        // This narrow strip leaves bookmarks, fold controls and the native
        // line-number gutter alone. Only hit-test what was actually painted.
        let hits = Rc::new(RefCell::new(Vec::new()));
        let painted = hits.clone();
        let marks = canvas(
            |_, _, _| (),
            move |bounds, _, w, cx| {
                let mut spans = painted.borrow_mut();
                spans.clear();
                let s = editor.read(cx);
                let Some(visible) = s.visible_row_range() else {
                    return;
                };
                let folds = s.display_map().folded_ranges();
                // Step through visible rows, jumping over entire nested folds.
                let rows = std::iter::successors(Some(visible.start), |&row| {
                    let next = folds
                        .binary_search_by_key(&row, |f| f.start_line)
                        .map_or(row + 1, |i| folds[i].end_line.max(row + 1));
                    (next < visible.end).then_some(next)
                });
                for row in rows.take(512) {
                    let i = hunks.partition_point(|h| h.rows.end <= row);
                    let Some(h) = hunks.get(i) else { break };
                    if h.rows.contains(&row)
                        && let Some(area) = s.row_bounds(row)
                    {
                        let y = area.top().max(bounds.top());
                        let end = area.bottom().min(bounds.bottom());
                        if end > y {
                            let rect = Bounds::new(
                                point(bounds.left() + px(1.), y),
                                size(px(4.), end - y),
                            );
                            w.paint_quad(fill(rect, h.color()));
                            spans.push((y..end, i));
                        }
                    }
                }
            },
        )
        .size_full();
        Some(
            div()
                .id("change-rail")
                .absolute()
                .top_0()
                .bottom_0()
                .left_0()
                .w(px(7.))
                .child(marks)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |s, event: &MouseDownEvent, w, cx| {
                        let hit = hits
                            .borrow()
                            .iter()
                            .find(|(ys, _)| ys.contains(&event.position.y))
                            .map(|(_, i)| *i);
                        if let Some(index) = hit {
                            w.prevent_default();
                            cx.stop_propagation();
                            s.show_change(id, revision, index, w, cx);
                        }
                    }),
                )
                .into_any_element(),
        )
    }
}
