use super::*;
use crate::explore::{query_field, query_value, query_view};
use component::{
    Disableable, Selectable, Sizable,
    button::{Button, ButtonVariants},
    h_flex,
    input::{self, TextareaState},
    tooltip::Tooltip,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use ui::{Palette, tool};

const SAVED: usize = 8;

pub(in crate::previewer) struct Panel {
    pub include: Entity<TextareaState>,
    pub exclude: Entity<TextareaState>,
    _subscriptions: [Subscription; 2],
    rule: Rule,
    visible: Option<Arc<Index>>,
    latest: Option<Arc<Index>>,
    added: Option<usize>,
    invalid: bool,
    error: bool,
    request: u64,
    task: Option<(Rule, Task<()>)>,
}

impl Panel {
    pub fn composing(&self, cx: &App) -> bool {
        self.include.read(cx).is_composing() || self.exclude.read(cx).is_composing()
    }

    pub fn get(&self, page: &Arc<Page>) -> Option<&Arc<Index>> {
        if self.invalid {
            return None;
        }
        [self.visible.as_ref(), self.latest.as_ref()]
            .into_iter()
            .flatten()
            .find(|view| Arc::ptr_eq(&view.page, page) && view.matcher.rule == self.rule)
    }

    fn new(owner: &Workspace, w: &mut Window, cx: &mut Cx) -> Box<Self> {
        let mut field = |hint| query_field(String::new(), hint, w, cx);
        let include = field(owner.tr("包含 · ERROR|超时", "Include · ERROR|WARN"));
        let exclude = field(owner.tr("排除 · 用 | 分隔", "Exclude · separate with |"));
        let mut watch = |input: &Entity<TextareaState>| {
            cx.observe(input, |s, input, cx| {
                let Some(Content::Browser(b)) = &mut s.previewer.content else {
                    return;
                };
                let Some(panel) = b.filter.as_deref_mut() else {
                    return;
                };
                if panel.composing(cx) || (input != panel.include && input != panel.exclude) {
                    return;
                }
                let term = |q: &Entity<TextareaState>| {
                    query_value(q.read(cx), MAX_RULE_BYTES).filter(|s| valid(s))
                };
                let (Some(include), Some(exclude)) = (term(&panel.include), term(&panel.exclude))
                else {
                    if !panel.invalid {
                        panel.invalid = true;
                        panel.request = panel.request.wrapping_add(1);
                        panel.task = None;
                        panel.latest = None;
                        b.selection = Selection::default();
                        cx.notify();
                    }
                    return;
                };
                if panel.invalid
                    || include.as_ref() != panel.rule.include
                    || exclude.as_ref() != panel.rule.exclude
                {
                    panel.invalid = false;
                    panel.rule.include = include.to_string();
                    panel.rule.exclude = exclude.to_string();
                    s.refresh_log_filter(cx);
                }
            })
        };
        Box::new(Self {
            _subscriptions: [watch(&include), watch(&exclude)],
            include,
            exclude,
            rule: Rule::default(),
            visible: None,
            latest: None,
            added: None,
            invalid: false,
            error: false,
            request: 0,
            task: None,
        })
    }
}

#[derive(Clone, Copy)]
enum Edit {
    Case,
    Context,
    Save,
    Remove,
    Next,
}

impl Browser {
    pub(in crate::previewer) fn filter_view(&self) -> Option<&Arc<Index>> {
        self.filter.as_ref()?.get(self.page.as_ref()?)
    }

    pub(in crate::previewer) fn added_matches(&self) -> Option<usize> {
        self.additions?;
        self.filter_view()?;
        let panel = self.filter.as_ref()?;
        panel.get(self.pending.as_ref()?)?;
        panel.added
    }

    pub(in crate::previewer) fn displays(
        &self,
        page: &Arc<Page>,
        filter: Option<&Arc<Index>>,
    ) -> bool {
        self.find.is_none()
            && self.page.as_ref().is_some_and(|p| Arc::ptr_eq(p, page))
            && match (self.filter_view(), filter) {
                (None, None) => self.filter.is_none(),
                (Some(view), Some(old)) => Arc::ptr_eq(view, old),
                _ => false,
            }
    }

    // Publish a snapshot and its index together. A newer poll can already
    // be queued. Keep that one pending and rebase its counts before painting.
    pub(in crate::previewer) fn advance_tail(&mut self) {
        if self.paused {
            return;
        }
        let Some(pending) = &self.pending else { return };
        let page = if let Some(panel) = self.filter.as_deref_mut() {
            if panel.task.is_some() {
                return;
            }
            let Some(index) = panel.latest.take().filter(|i| i.matcher.rule == panel.rule) else {
                return;
            };
            let page = index.page.clone();
            panel.visible = Some(index);
            panel.added = None;
            page
        } else {
            pending.clone()
        };
        if Arc::ptr_eq(pending, &page) {
            self.pending = None;
            self.additions = None;
        } else {
            self.additions = pending.additions(&page);
        }
        self.selection = Selection::default();
        self.page = Some(page);
    }
}

impl Workspace {
    // Only the preview list itself owns these keys. Input fields keep their
    // native cursor/clipboard actions and the editor never changes selection.
    pub(in crate::previewer) fn log_key(
        &mut self,
        event: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        if self.composing(cx) || self.native_dialog || w.has_active_dialog(cx) {
            return;
        }
        let Some(Content::Browser(b)) = &mut self.previewer.content else {
            return;
        };
        if !b.focus.is_focused(w) || b.find.is_some() {
            return;
        }
        let key = &event.keystroke;
        let mods = key.modifiers;
        if key.key == "c" && mods.secondary(cx) && mods.number_of_modifiers() == 1 {
            if !b.selection.rows.is_empty() {
                cx.stop_propagation();
                self.extract_selected_log(false, w, cx);
            }
            return;
        }
        if mods.number_of_modifiers() > u8::from(mods.shift)
            || !matches!(key.key.as_str(), "up" | "down")
        {
            return;
        }
        let Some(page) = b.page.as_ref() else { return };
        let filter = b.filter_view().cloned();
        if b.filter.is_some() && filter.is_none() {
            return;
        }
        let count = filter
            .as_ref()
            .map_or(page.rows.len(), |view| view.visible.len());
        if count == 0 {
            return;
        }
        let initial = if b.following { count - 1 } else { 0 };
        let row = b.selection.cursor.map_or(initial, |i| {
            if key.key == "up" {
                i.saturating_sub(1)
            } else {
                (i + 1).min(count - 1)
            }
        });
        b.selection.rows = Arc::default();
        let extend = mods.shift && b.selection.anchor.is_some();
        b.selection.toggle(page, filter.as_deref(), row, extend);
        self.previewer.pause(true);
        self.previewer
            .scroll
            .scroll_to_item(row, ScrollStrategy::Nearest);
        cx.stop_propagation();
        cx.notify();
    }

    pub(in crate::previewer) fn toggle_log_filter(&mut self, w: &mut Window, cx: &mut Cx) {
        if self.composing(cx) || self.native_dialog || w.has_active_dialog(cx) {
            return;
        }
        let Some(Content::Browser(b)) = &self.previewer.content else {
            return;
        };
        if !b.following || b.find.is_some() {
            return;
        }
        let next = b.filter.is_none().then(|| Panel::new(self, w, cx));
        let Some(Content::Browser(b)) = &mut self.previewer.content else {
            return;
        };
        b.selection = Selection::default();
        b.filter = next;
        if let Some(filter) = &b.filter {
            filter.include.focus_handle(cx).focus(w, cx);
            self.refresh_log_filter(cx);
        } else {
            b.focus.focus(w, cx);
            if !b.paused {
                b.advance_tail();
                self.previewer.scroll.scroll_to_bottom();
            }
        }
        cx.notify();
    }

    pub(in crate::previewer) fn refresh_log_filter(&mut self, cx: &mut Cx) {
        let Some(Content::Browser(b)) = &mut self.previewer.content else {
            return;
        };
        let Some(panel) = b.filter.as_deref_mut() else {
            return;
        };
        if panel.invalid {
            return;
        }
        let Some(page) = b.page.clone() else { return };
        let pending = b.pending.clone();
        if panel
            .task
            .as_ref()
            .is_some_and(|(rule, _)| *rule == panel.rule)
        {
            // Coalesce incoming pages, not rule changes. A slow filter must
            // still make progress when the file changes on every poll.
            return;
        }
        let visible = panel.get(&page).cloned();
        if visible.is_some()
            && pending
                .as_ref()
                .is_none_or(|page| panel.get(page).is_some())
        {
            // A quick edit may switch back to the displayed rule while a
            // different rule is still being evaluated in the background.
            panel.request = panel.request.wrapping_add(1);
            panel.task = None;
            panel.error = false;
            b.advance_tail();
            cx.notify();
            return;
        }
        if visible.is_none() {
            b.selection = Selection::default();
        }
        let previous = visible
            .or_else(|| panel.latest.clone())
            .or_else(|| panel.visible.clone());
        let latest = panel.latest.clone();
        let rule = panel.rule.clone();
        let count = b.additions.is_some();
        let input = panel.include.clone();
        let serial = self.previewer.serial;
        panel.request = panel.request.wrapping_add(1);
        let request = panel.request;
        panel.error = false;
        panel.task = Some((
            rule.clone(),
            cx.spawn(async move |weak, cx| {
                let result = cx
                    .background_spawn(async move {
                        let current = Index::build(page, &rule, previous.as_ref())?;
                        let pending = pending
                            .map(|next| {
                                Index::build(next, &rule, latest.as_ref().or(Some(&current)))
                            })
                            .transpose()?;
                        let added = pending
                            .as_ref()
                            .filter(|_| count)
                            .map(|latest| latest.added_since(&current));
                        Ok::<_, ()>((current, pending, added))
                    })
                    .await;
                let _ = weak.update(cx, |s, cx| {
                    if serial != s.previewer.serial {
                        return;
                    }
                    let Some(Content::Browser(b)) = &mut s.previewer.content else {
                        return;
                    };
                    let Some(panel) = b.filter.as_deref_mut() else {
                        return;
                    };
                    if panel.include != input || panel.request != request {
                        return;
                    }
                    panel.task = None;
                    match result {
                        Ok((visible, latest, added)) => {
                            panel.visible = Some(visible);
                            panel.latest = latest;
                            panel.added = added;
                            let queued = b
                                .pending
                                .as_ref()
                                .is_some_and(|next| panel.get(next).is_none());
                            b.advance_tail();
                            if b.following && !b.paused {
                                s.previewer.scroll.scroll_to_bottom();
                            }
                            if queued {
                                s.refresh_log_filter(cx);
                            }
                        }
                        Err(()) => panel.error = true,
                    }
                    cx.notify();
                });
            }),
        ));
        cx.notify();
    }

    fn edit_filter(&mut self, edit: Edit, w: &mut Window, cx: &mut Cx) {
        if self.composing(cx) {
            return;
        }
        let Some(Content::Browser(b)) = &mut self.previewer.content else {
            return;
        };
        let Some(f) = b.filter.as_deref_mut() else {
            return;
        };
        let saved = &mut self.previewer.tail_rules;
        if f.invalid && !matches!(edit, Edit::Next) {
            return;
        }
        match edit {
            Edit::Case => f.rule.sensitive = !f.rule.sensitive,
            Edit::Context => f.rule.context = !f.rule.context,
            Edit::Save => {
                saved.retain(|rule| *rule != f.rule);
                saved.insert(0, f.rule.clone());
                saved.truncate(SAVED);
            }
            Edit::Remove => saved.retain(|rule| *rule != f.rule),
            Edit::Next => {
                if saved.is_empty() {
                    return;
                }
                let i = saved
                    .iter()
                    .position(|rule| *rule == f.rule)
                    .map_or(0, |i| (i + 1) % saved.len());
                f.rule = saved[i].clone();
                f.invalid = false;
                f.include.update(cx, |field, cx| {
                    field.set_value(f.rule.include.clone(), w, cx)
                });
                f.exclude.update(cx, |field, cx| {
                    field.set_value(f.rule.exclude.clone(), w, cx)
                });
            }
        }
        f.include.focus_handle(cx).focus(w, cx);
        self.refresh_log_filter(cx);
        cx.notify();
    }

    pub(in crate::previewer) fn log_filter_controls(
        &self,
        b: &Browser,
        f: &Panel,
        p: Palette,
        cx: &mut Cx,
    ) -> AnyElement {
        let include = query_view(
            "tail-include",
            &f.include,
            self.tr(
                "包含任一关键词，用竖线分隔",
                "Include any keyword, separated by |",
            ),
            false,
            cx,
        );
        let exclude = query_view(
            "tail-exclude",
            &f.exclude,
            self.tr(
                "排除任一关键词，用竖线分隔",
                "Exclude any keyword, separated by |",
            ),
            false,
            cx,
        );
        let chip = |id: &'static str, label: &'static str, hint: &'static str, active, edit| {
            Button::new(id)
                .small()
                .compact()
                .ghost()
                .disabled(f.invalid)
                .label(label)
                .selected(active)
                .toggled(active)
                .tooltip(hint)
                .accessibility_label(hint)
                .when(active, |el| el.bg(p.selected).text_color(p.accent))
                .on_click(cx.listener(move |s, _, w, cx| s.edit_filter(edit, w, cx)))
        };
        let include = h_flex().h(px(33.)).gap_1().child(include).child(chip(
            "tail-case",
            "Aa",
            self.tr("区分大小写", "Match case"),
            f.rule.sensitive,
            Edit::Case,
        ));
        let exclude = h_flex().h(px(33.)).gap_1().child(exclude).child(chip(
            "tail-only",
            self.tr("仅匹配", "Only"),
            self.tr("只显示命中行", "Show matching lines only"),
            !f.rule.context,
            Edit::Context,
        ));
        let saved = &self.previewer.tail_rules;
        let active = !f.invalid && saved.contains(&f.rule);
        let empty =
            terms(&f.rule.include).next().is_none() && terms(&f.rule.exclude).next().is_none();
        let save = if active {
            self.tr("从本窗口移除这条规则", "Remove this rule from the window")
        } else {
            self.tr(
                "在本窗口保存规则，最多 8 条",
                "Save rule in this window (up to 8)",
            )
        };
        let next = self.tr("切换到下一条已存规则", "Cycle through saved rules");
        let status = b
            .filter_view()
            .map(|index| format!("{} {}", index.hits.len(), self.tr("行", "lines")))
            .unwrap_or_else(|| {
                if f.invalid {
                    self.tr(
                        "每框限单行、512 字节、6 个词",
                        "One line, 512 bytes and 6 terms per field",
                    )
                    .into()
                } else if f.error {
                    self.tr("规则过长", "Rule too long").into()
                } else {
                    "…".into()
                }
            });
        let tip = status.clone();
        let summary = h_flex()
            .h(px(28.))
            .gap_1()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(p.sub)
                    .text_size(px(12.))
                    .id("tail-summary")
                    .test_support()
                    .aria_label(status.clone())
                    .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
                    .child(status),
            )
            .child(
                tool("tail-save", "save", save)
                    .selected(active)
                    .toggled(active)
                    .disabled(f.invalid || empty)
                    .when(active, |el| el.bg(p.selected).text_color(p.accent))
                    .on_click(cx.listener(move |s, _, w, cx| {
                        s.edit_filter(if active { Edit::Remove } else { Edit::Save }, w, cx)
                    })),
            )
            .child(
                tool("tail-next-rule", "chevrons-right", next)
                    .disabled(saved.is_empty())
                    .on_click(cx.listener(|s, _, w, cx| s.edit_filter(Edit::Next, w, cx))),
            );
        v_flex()
            .px_1()
            .flex_shrink_0()
            .bg(p.chrome)
            .capture_action(cx.listener(|_, _: &input::Enter, _, cx| cx.stop_propagation()))
            .child(include)
            .child(exclude)
            .child(summary)
            .into_any_element()
    }

    pub(in crate::previewer) fn select_log_line(
        &mut self,
        page: &Arc<Page>,
        filter: Option<&Arc<Index>>,
        i: usize,
        shift: bool,
        cx: &mut Cx,
    ) {
        if self.composing(cx) {
            return;
        }
        let Some(Content::Browser(b)) = &mut self.previewer.content else {
            return;
        };
        if !b.displays(page, filter)
            || i >= filter.map_or(page.rows.len(), |view| view.visible.len())
        {
            return;
        }
        b.selection
            .toggle(page, filter.map(AsRef::as_ref), i, shift);
        self.previewer.pause(true);
        cx.notify();
    }

    pub(in crate::previewer) fn clear_log_selection(&mut self, cx: &mut Cx) {
        if let Some(Content::Browser(b)) = &mut self.previewer.content {
            b.selection = Selection::default();
            cx.notify();
        }
    }

    fn extract_selected_log(&mut self, open: bool, w: &mut Window, cx: &mut Cx) {
        if self.composing(cx)
            || self.native_dialog
            || self.navigator.is_some()
            || self.explore.visible()
            || w.has_active_dialog(cx)
        {
            return;
        }
        let Some(Content::Browser(b)) = &self.previewer.content else {
            return;
        };
        let Some(page) = &b.page else { return };
        if b.selection.rows.is_empty() {
            return;
        }
        // Clicking freezes the visible snapshot. Always copy those exact
        // bytes, even if a paused log has since been replaced on disk.
        let selected = b.selection.extract(page);
        if open {
            let selected = storage::normalize_lines(selected);
            self.append(Document::default(), selected, true, None, w, cx);
            self.activate(self.tabs.len() - 1, w, cx);
        } else {
            cx.write_to_clipboard(ClipboardItem::new_string(selected));
        }
    }

    pub(in crate::previewer) fn log_selection_controls(
        &self,
        count: usize,
        p: Palette,
        cx: &mut Cx,
    ) -> AnyElement {
        let title = format!("{count} {}", self.tr("行", "lines"));
        h_flex()
            .px_1()
            .h(px(29.))
            .gap_1()
            .flex_shrink_0()
            .bg(p.chrome)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(12.))
                    .text_color(p.sub)
                    .child(title),
            )
            .child(
                tool(
                    "copy-page-selection",
                    "copy",
                    self.tr("复制选中行（限当前页）", "Copy selected lines on this page"),
                )
                .on_click(cx.listener(|s, _, w, cx| s.extract_selected_log(false, w, cx))),
            )
            .child(
                tool(
                    "extract-page-selection",
                    "plus",
                    self.tr(
                        "提取选中行到草稿（限当前页）",
                        "Open selected lines on this page in a draft",
                    ),
                )
                .on_click(cx.listener(|s, _, w, cx| s.extract_selected_log(true, w, cx))),
            )
            .child(
                tool(
                    "clear-page-selection",
                    "x",
                    self.tr("取消选择", "Clear selection"),
                )
                .on_click(cx.listener(|s, _, _, cx| s.clear_log_selection(cx))),
            )
            .into_any_element()
    }
}
