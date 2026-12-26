//! Window-local terms, independent of each tab's live query and replace fields.
//! No entry is serialized, including when the workspace is checkpointed.
use super::*;
use gpui_kit::base::{InputBase, input::InputAccessibility};

const LIMIT: usize = 20;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Field {
    Query,
    Replacement,
}

impl Field {
    fn input(self, panel: &Panel) -> &Entity<TextareaState> {
        match self {
            Self::Query => &panel.query,
            Self::Replacement => &panel.replacement,
        }
    }
}

#[derive(Default)]
pub(crate) struct FindHistory {
    queries: Vec<SharedString>,
    replacements: Vec<SharedString>,
}

impl FindHistory {
    fn terms(&self, field: Field) -> &[SharedString] {
        match field {
            Field::Query => &self.queries,
            Field::Replacement => &self.replacements,
        }
    }

    fn terms_mut(&mut self, field: Field) -> &mut Vec<SharedString> {
        match field {
            Field::Query => &mut self.queries,
            Field::Replacement => &mut self.replacements,
        }
    }

    pub(super) fn remember(&mut self, field: Field, value: SharedString) {
        // Replacements can be as long as a document. Do not retain large
        // pastes after the owning tab is closed or truncate them into new terms.
        if value.is_empty() || value.len() > MAX_PATTERN {
            return;
        }
        let entries = self.terms_mut(field);
        if entries.first() == Some(&value) {
            return;
        }
        entries.retain(|previous| previous != &value);
        entries.insert(0, value);
        entries.truncate(LIMIT);
    }
}

pub(super) struct Selection {
    pub(super) field: Field,
    pub(super) index: usize,
    scroll: UniformListScrollHandle,
}

pub(super) fn field(w: &mut Window, cx: &mut Cx) -> Entity<TextareaState> {
    cx.new(|cx| {
        let mut state = TextareaState::new(w, cx)
            .auto_grow(1, 3)
            .soft_wrap(false)
            .indent_with_tab(false)
            .searchable(false);
        state.set_editor_paddings(Edges {
            top: px(3.),
            bottom: px(3.),
            left: px(5.),
            right: px(5.),
        });
        state.on_context_menu(std::rc::Rc::new(|_, capabilities, position, w, cx| {
            input::default_context_menu(component::native_menu::NativeMenu::new(), capabilities)
                .show(position, w, cx);
        }));
        state
    })
}

// The inner textarea owns its input handler, selection and tab stop. Delegate
// value and focus to that one editor and keep the frame's stable ID.
#[derive(IntoElement)]
struct FindInput {
    state: Entity<TextareaState>,
    id: &'static str,
    label: &'static str,
    help: &'static str,
    icon: Option<&'static str>,
    expanded: bool,
}

impl RenderOnce for FindInput {
    fn render(self, w: &mut Window, cx: &mut App) -> impl IntoElement {
        let p = ui::Palette::new(cx);
        let focus = self.state.focus_handle(cx);
        let focused = focus.is_focused(w);
        self.state.update(cx, |s, _| {
            s.set_accessibility(
                InputAccessibility::new(Some(Role::MultilineTextInput))
                    .with_label(Some(self.label.into()))
                    .with_accessibility_id(Some(self.id.into()))
                    .with_expanded(Some(self.expanded)),
            );
        });
        InputBase::new(self.id)
            .semantic_owner(self.state.entity_id())
            .focused(focused)
            .min_w_0()
            .flex_1()
            .flex()
            .flex_row()
            .items_center()
            .rounded_md()
            .border_1()
            .border_color(if focused { p.accent } else { p.rule })
            .bg(p.paper)
            .text_color(p.ink)
            .text_size(px(13.))
            .line_height(px(19.))
            .when_some(self.icon, |el, icon| {
                el.pl_1().child(ui::icon(icon).text_color(p.sub))
            })
            .on_mouse_down(MouseButton::Left, move |_, w, cx| {
                if !w.default_prevented() {
                    focus.focus(w, cx);
                }
            })
            .tooltip(move |w, cx| component::tooltip::Tooltip::new(self.help).build(w, cx))
            .child(div().min_w_0().flex_1().child(self.state))
    }
}

impl Workspace {
    pub(super) fn focused_find_field(&self, w: &Window, cx: &App) -> Option<Field> {
        let p = self.tabs.get(self.layout.active)?.search.as_ref()?;
        if !p.open || p.line.is_some() {
            return None;
        }
        [Field::Query, Field::Replacement]
            .into_iter()
            .find(|&field| field.input(p).focus_handle(cx).is_focused(w))
    }

    pub(super) fn insert_find_character(
        &mut self,
        text: &'static str,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        if !self.composing(cx)
            && let Some(field) = self.focused_find_field(w, cx)
            && let Some(panel) = &self.tabs[self.layout.active].search
        {
            field.input(panel).update(cx, |state, cx| {
                state.replace_text_in_range(None, text, w, cx);
            });
        }
    }

    pub(super) fn dismiss_history(&mut self, cx: &mut Cx) -> bool {
        if self
            .tabs
            .get_mut(self.layout.active)
            .and_then(|t| t.search.as_mut())
            .and_then(|p| p.history.take())
            .is_none()
        {
            return false;
        }
        cx.notify();
        true
    }

    pub(super) fn toggle_history(&mut self, field: Field, w: &mut Window, cx: &mut Cx) {
        if self.composing(cx) {
            return;
        }
        let Some(p) = self.tabs[self.layout.active]
            .search
            .as_mut()
            .filter(|p| p.open && p.line.is_none())
        else {
            return;
        };
        if field == Field::Replacement && !p.replace_open {
            return;
        }
        let previous = p.history.take();
        field.input(p).focus_handle(cx).focus(w, cx);
        if previous.is_none_or(|old| old.field != field) {
            p.history = Some(Selection {
                field,
                index: 0,
                scroll: UniformListScrollHandle::new(),
            });
        }
        cx.notify();
    }

    pub(super) fn move_history(&mut self, next: bool, w: &mut Window, cx: &mut Cx) {
        let field = self.focused_find_field(w, cx);
        let Some(h) = self.tabs[self.layout.active]
            .search
            .as_mut()
            .and_then(|p| p.history.as_mut())
        else {
            return;
        };
        if Some(h.field) != field {
            self.dismiss_history(cx);
            return;
        }
        cx.stop_propagation();
        let count = self.find_history.terms(h.field).len();
        if count > 0 {
            h.index = (h.index + if next { 1 } else { count - 1 }) % count;
            h.scroll.scroll_to_item(h.index, ScrollStrategy::Nearest);
            cx.notify();
        }
    }

    pub(super) fn choose_history(
        &mut self,
        index: usize,
        remove: bool,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        if self.composing(cx) {
            return;
        }
        let Some(panel) = self.tabs[self.layout.active].search.as_mut() else {
            return;
        };
        let Some(h) = &mut panel.history else { return };
        let field = h.field;
        let entries = self.find_history.terms_mut(field);
        let value = entries.get(index).cloned();
        if remove && value.is_some() {
            entries.remove(index);
            h.index = index.min(entries.len().saturating_sub(1));
            h.scroll.scroll_to_item(h.index, ScrollStrategy::Nearest);
            field.input(panel).focus_handle(cx).focus(w, cx);
        } else {
            panel.history = None;
            if let Some(value) = value {
                panel.cancel();
                field.input(panel).update(cx, |state, cx| {
                    state.set_value(value, w, cx);
                    state.focus_handle(cx).focus(w, cx);
                    state.select_all(w, cx);
                });
                if field == Field::Query {
                    self.highlight(cx);
                }
            }
        }
        cx.notify();
    }

    fn clear_find_history(&mut self, w: &mut Window, cx: &mut Cx) {
        if !self.composing(cx)
            && let Some(panel) = self.tabs[self.layout.active].search.as_mut()
            && let Some(h) = panel.history.take()
        {
            self.find_history.terms_mut(h.field).clear();
            h.field.input(panel).focus_handle(cx).focus(w, cx);
            cx.notify();
        }
    }

    pub(super) fn find_field(
        &self,
        panel: &Panel,
        field: Field,
        compact: bool,
        cx: &Cx,
    ) -> impl IntoElement {
        let p = ui::Palette::new(cx);
        let (id, button, icon, label, hint) = match field {
            Field::Query => (
                "rx-query",
                "rx-query-history",
                "search",
                self.tr("查找", "Find"),
                self.tr("查找历史  Alt+↓", "Find history  Alt+↓"),
            ),
            Field::Replacement => (
                "rx-replacement",
                "rx-replacement-history",
                "replace",
                self.tr("替换为", "Replace with"),
                self.tr("替换历史  Alt+↓", "Replace history  Alt+↓"),
            ),
        };
        let expanded = panel.history.as_ref().is_some_and(|h| h.field == field);
        let help = if cfg!(target_os = "macos") {
            self.tr(
                "⌘+Enter 换行，⌘+Shift+空格插入制表符",
                "⌘+Enter for a new line, ⌘+Shift+Space for a tab",
            )
        } else {
            self.tr(
                "Ctrl+Enter 换行，Ctrl+Shift+空格插入制表符",
                "Ctrl+Enter for a new line, Ctrl+Shift+Space for a tab",
            )
        };
        h_flex()
            .min_w_0()
            .flex_1()
            .gap_1()
            .child(FindInput {
                state: field.input(panel).clone(),
                id,
                label,
                help,
                icon: compact.then_some(icon),
                expanded,
            })
            .child(
                ui::tool(button, "chevron-down", hint)
                    .tab_index(3)
                    .aria_expanded(expanded)
                    .when(expanded, |el| el.bg(p.selected))
                    .on_click(cx.listener(move |s, _, w, cx| s.toggle_history(field, w, cx))),
            )
    }

    pub(super) fn history_view(&self, selected: &Selection, cx: &mut Cx) -> impl IntoElement {
        let p = ui::Palette::new(cx);
        let entries = self.find_history.terms(selected.field);
        let field = selected.field;
        let count = entries.len();
        let title = match field {
            Field::Query => self.tr("查找历史", "Find history"),
            Field::Replacement => self.tr("替换历史", "Replace history"),
        };
        let weak = cx.weak_entity();
        let remove = self.tr("删除此项  Delete", "Remove entry  Delete");
        let list = uniform_list("rx-history-list", count, move |range, _, cx| {
            weak.update(cx, |s, cx| {
                let Some(selection) = s.tabs[s.layout.active]
                    .search
                    .as_ref()
                    .and_then(|panel| panel.history.as_ref())
                    .filter(|h| h.field == field)
                else {
                    return vec![];
                };
                let entries = s.find_history.terms(field);
                range
                    .filter_map(|i| {
                        let text = entries.get(i)?;
                        let label: String = text
                            .chars()
                            .take(140)
                            .map(|c| match c {
                                '\n' => '↵',
                                '\t' => '⇥',
                                _ => c,
                            })
                            .collect();
                        let chosen = i == selection.index;
                        Some(
                            h_flex()
                                .h(px(25.))
                                .w_full()
                                .px_1()
                                .gap_1()
                                .when(chosen, |row| row.bg(p.selected))
                                .child(
                                    div()
                                        .id(("rx-history-item", i))
                                        .test_support()
                                        .role(Role::ListBoxOption)
                                        .aria_selected(chosen)
                                        .aria_label(label.clone())
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .cursor_pointer()
                                        .hover(move |row| row.bg(p.hover))
                                        .child(label)
                                        .on_click(cx.listener(move |s, _, w, cx| {
                                            s.choose_history(i, false, w, cx)
                                        })),
                                )
                                .child(
                                    Button::new(("rx-history-delete", i))
                                        .xsmall()
                                        .ghost()
                                        .tab_stop(false)
                                        .icon(ui::icon("x"))
                                        .accessibility_label(remove)
                                        .tooltip(remove)
                                        .on_click(cx.listener(move |s, _, w, cx| {
                                            s.choose_history(i, true, w, cx)
                                        })),
                                ),
                        )
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default()
        })
        .track_scroll(&selected.scroll)
        .h(px(25. * count.min(3) as f32))
        .w_full();
        v_flex()
            .bg(p.paper)
            .rounded_md()
            .border_1()
            .border_color(p.rule)
            .child(
                h_flex()
                    .h(px(26.))
                    .px_1()
                    .gap_2()
                    .text_size(px(12.))
                    .text_color(p.sub)
                    .child(title)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(if entries.is_empty() {
                                self.tr("暂无历史", "No history").to_owned()
                            } else {
                                format!("{} / {count}", selected.index + 1)
                            }),
                    )
                    .when(count > 0, |el| {
                        el.child(
                            Button::new("rx-history-clear")
                                .xsmall()
                                .ghost()
                                .tab_index(4)
                                .label(self.tr("清空", "Clear"))
                                .on_click(cx.listener(|s, _, w, cx| s.clear_find_history(w, cx))),
                        )
                    })
                    .child(
                        ui::tool(
                            "rx-history-close",
                            "x",
                            self.tr("关闭历史", "Close history"),
                        )
                        .tab_index(4)
                        .on_click(cx.listener(move |s, _, w, cx| s.toggle_history(field, w, cx))),
                    ),
            )
            .when(count > 0, |el| el.child(list))
    }
}

#[cfg(test)]
mod tests {
    use super::{Field, FindHistory, LIMIT, MAX_PATTERN};

    #[test]
    fn submitted_terms_are_bounded_deduplicated_and_independent() {
        let mut history = FindHistory::default();
        for i in 0..=LIMIT {
            history.remember(Field::Query, i.to_string().into());
        }
        history.remember(Field::Query, "4".into());
        history.remember(Field::Query, "".into());
        history.remember(Field::Replacement, "4".into());
        history.remember(Field::Replacement, "🦀".repeat(MAX_PATTERN / 4 + 1).into());
        let queries = history.terms(Field::Query);
        assert_eq!(queries.len(), LIMIT);
        assert_eq!(queries[0].as_ref(), "4");
        assert_eq!(queries[1].as_ref(), "20");
        assert!(!queries.iter().any(|item| item.as_ref() == "0"));
        assert_eq!(history.terms(Field::Replacement).len(), 1);
    }
}
