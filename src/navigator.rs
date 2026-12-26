//! Prefer live tabs. Directory and outline results are populated on demand.
mod quick;
use super::*;
use component::{
    WindowExt, h_flex,
    input::{self, Input, InputState},
    tooltip::Tooltip,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use menus::display_path;
use std::collections::HashMap;
use ui::{Palette, icon};

pub(super) fn bind(cx: &mut App) {
    // The single-line input already binds Up, Down, Enter and Escape.
    let scope = Some("RunepadNavigator > Input");
    let mac = cfg!(target_os = "macos");
    cx.bind_keys([
        KeyBinding::new("tab", input::MoveDown, scope),
        KeyBinding::new("shift-tab", input::MoveUp, scope),
        KeyBinding::new(if mac { "cmd-p" } else { "ctrl-p" }, input::Escape, scope),
        KeyBinding::new(if mac { "cmd-w" } else { "ctrl-w" }, input::Escape, scope),
    ]);
}

pub(super) struct Navigator {
    input: Entity<InputState>,
    committed: SharedString,
    _change: Subscription,
    previous: Option<FocusHandle>,
    // Stable IDs only. A pending async action may change the workspace.
    results: Vec<usize>,
    quick: quick::Quick,
    selected: usize,
    scroll: UniformListScrollHandle,
}

impl Navigator {
    pub(super) fn composing(&self, cx: &App) -> bool {
        self.input.read(cx).is_composing()
    }

    // The tab list can change after ranking starts. Use the same normalized
    // path keys as the background filter, without probing the filesystem.
    fn remove_open_paths(&mut self, tabs: &[Tab]) -> HashMap<String, usize> {
        if !self
            .quick
            .rows
            .iter()
            .any(|item| matches!(item.target, quick::Target::Path(..)))
        {
            return HashMap::new();
        }
        let opened: HashMap<_, _> = tabs
            .iter()
            .filter_map(|tab| Some((storage::path_key(tab.doc.path.as_deref()?), tab.id)))
            .collect();
        self.quick.rows.retain(|item| !matches!(&item.target,quick::Target::Path(path,_) if opened.contains_key(&storage::path_key(path))));
        opened
    }

    // A file may finish opening, closing or saving under a new name while
    // the filter is live. Follow the selection even if it became a live tab.
    pub(super) fn refresh(&mut self, tabs: &[Tab]) {
        let extra = self
            .selected
            .checked_sub(self.results.len())
            .and_then(|i| self.quick.rows.get(i))
            .map(|item| item.target.clone());
        let opened = self.remove_open_paths(tabs);
        let id = self
            .results
            .get(self.selected)
            .copied()
            .or_else(|| match &extra {
                Some(quick::Target::Path(path, _)) => opened.get(&storage::path_key(path)).copied(),
                _ => None,
            });
        self.results = quick::open_tabs(tabs, &self.committed);
        self.selected = id
            .and_then(|id| self.results.iter().position(|&other| other == id))
            .or_else(|| {
                extra.and_then(|target| {
                    self.quick
                        .rows
                        .iter()
                        .position(|item| item.target == target)
                        .map(|i| self.results.len() + i)
                })
            })
            .unwrap_or(0);
        self.scroll
            .scroll_to_item(self.selected, ScrollStrategy::Nearest);
    }

    pub(super) fn activated_in_background(&mut self, tabs: &[Tab], w: &mut Window, cx: &mut Cx) {
        self.previous = None;
        self.refresh(tabs);
        self.input.focus_handle(cx).focus(w, cx);
    }
}

fn rank(name: &str, path: Option<&Path>, query: &str) -> Option<u8> {
    let name = name.to_lowercase();
    let mut chars = name.chars();
    if name == query {
        Some(0)
    } else if name.starts_with(query) {
        Some(1)
    } else if name.contains(query) {
        Some(2)
    } else if query.chars().all(|ch| chars.any(|c| c == ch)) {
        Some(3)
    } else {
        display_path(path?)
            .replace('\\', "/")
            .to_lowercase()
            .contains(query)
            .then_some(4)
    }
}

fn filter_tabs(tabs: &[Tab], query: &str) -> Vec<usize> {
    let query = query.trim().replace('\\', "/").to_lowercase();
    if query.is_empty() {
        return tabs.iter().map(|tab| tab.id).collect();
    }
    let mut hits: Vec<_> = tabs
        .iter()
        .filter_map(|tab| Some((rank(&tab.name(), tab.doc.path.as_deref(), &query)?, tab.id)))
        .collect();
    hits.sort_by_key(|(rank, _)| *rank);
    hits.into_iter().map(|(_, id)| id).collect()
}

// Windows can mix canonical verbatim paths and ordinary paths while
// restoring a session. Compare their display forms without touching disk.
fn folder_label<'a>(folder: &Path, roots: impl IntoIterator<Item = &'a Path>) -> String {
    let folder = display_path(folder);
    let path = Path::new(&folder);
    // The deepest matching root gives the shortest relative label, even
    // when roots are nested and their order changes.
    if let Some(short) = roots
        .into_iter()
        .filter_map(|root| {
            let root = display_path(root);
            let root = Path::new(&root);
            if !path.starts_with(root) {
                return None;
            }
            path.strip_prefix(root.parent()?).ok()
        })
        .min_by_key(|suffix| suffix.as_os_str().len())
    {
        return short.to_string_lossy().into_owned();
    }
    folder
}

// Keep the end of long paths visible to tell identically named files apart.
// The tooltip and accessible name always include the complete path.
fn tail(path: String, count: usize) -> String {
    match path.char_indices().rev().nth(count - 1) {
        Some((offset, _)) if offset > 0 => format!("…{}", &path[offset..]),
        _ => path,
    }
}

impl Workspace {
    pub(super) fn show_navigator(&mut self, w: &mut Window, cx: &mut Cx) {
        if self.loading
            || self.native_dialog
            || self.tabs.is_empty()
            || self.navigator.is_some()
            || self.explore.visible()
            || w.has_active_dialog(cx)
            || self.composing(cx)
        {
            return;
        }
        self.cancel_location_request();
        self.title_menu = None;
        let previous = w.focused(cx);
        let placeholder = self.tr(
            "文件名或路径 · :行 · @大纲 · >命令",
            "File or path · :line · @outline · >command",
        );
        let input = cx.new(|cx| {
            InputState::new(w, cx)
                .placeholder(placeholder)
                .validate(|s, _| s.len() <= 4096)
        });
        let change = cx.observe(&input, move |s, field, cx| {
            let state = field.read(cx);
            if state.is_composing() {
                return;
            }
            let query = state.value();
            if let Some(nav) = &mut s.navigator
                && nav.input == field
                && query != nav.committed
            {
                nav.committed = query;
                nav.results = quick::open_tabs(&s.tabs, &nav.committed);
                nav.selected = if nav.committed.trim().is_empty() {
                    s.layout.active
                } else {
                    0
                };
                nav.scroll
                    .scroll_to_item(nav.selected, ScrollStrategy::Nearest);
                s.query_quick(cx);
                cx.notify();
            }
        });
        input.focus_handle(cx).focus(w, cx);
        let scroll = UniformListScrollHandle::new();
        let selected = self.layout.active;
        scroll.scroll_to_item(selected, ScrollStrategy::Nearest);
        self.navigator = Some(Navigator {
            input,
            committed: SharedString::default(),
            _change: change,
            previous,
            results: filter_tabs(&self.tabs, ""),
            quick: Default::default(),
            selected,
            scroll,
        });
        cx.notify();
    }

    pub(super) fn show_tools(&mut self, w: &mut Window, cx: &mut Cx) {
        if self.navigator.is_some() {
            return;
        }
        self.show_navigator(w, cx);
        if let Some(n) = &self.navigator {
            n.input.update(cx, |s, cx| s.set_value(">", w, cx));
        }
    }

    fn move_choice(&mut self, next: bool, cx: &mut Cx) {
        let Some(nav) = &mut self.navigator else {
            return;
        };
        let count = nav.results.len() + nav.quick.rows.len();
        if count > 0 && !nav.composing(cx) {
            nav.selected = (nav.selected + if next { 1 } else { count - 1 }) % count;
            nav.scroll
                .scroll_to_item(nav.selected, ScrollStrategy::Nearest);
            cx.notify();
        }
    }

    fn dismiss_navigator(&mut self, w: &mut Window, cx: &mut Cx) {
        if self.composing(cx) || self.native_dialog {
            return;
        }
        let Some(nav) = self.navigator.take() else {
            return;
        };
        if let Some(prev) = nav.previous.filter(|handle| handle.is_rendered(w)) {
            prev.focus(w, cx);
        } else {
            self.focus_before_open(w, cx);
        }
        cx.notify();
    }

    fn choose_tab(&mut self, id: usize, w: &mut Window, cx: &mut Cx) {
        if self.loading || self.native_dialog || w.has_active_dialog(cx) || self.composing(cx) {
            return;
        }
        if self
            .navigator
            .as_ref()
            .is_some_and(|nav| nav.results.contains(&id))
            && let Some(i) = self.tabs.iter().position(|t| t.id == id)
        {
            let line = self
                .navigator
                .take()
                .and_then(|nav| quick::split_at_line(&nav.committed).1);
            if let Some((row, col)) = line {
                if let Some(path) = self.tabs[i].doc.path.clone() {
                    self.open_quick_path(path, line, w, cx);
                    return;
                }
                self.activate(i, w, cx);
                quick::go(&self.tabs[i], row, col, w, cx);
            } else {
                self.activate(i, w, cx);
            }
        }
    }

    fn choice_row(
        &self,
        row: usize,
        hints: &std::collections::HashMap<&Path, String>,
        compact: bool,
        p: Palette,
        cx: &mut Cx,
    ) -> Option<AnyElement> {
        let nav = self.navigator.as_ref()?;
        if row >= nav.results.len() {
            let entry = nav.quick.rows.get(row - nav.results.len())?;
            let selected = nav.selected == row;
            let badge = match &entry.target {
                quick::Target::Path(_, true) => self.tr("最近", "Recent"),
                quick::Target::Path(_, false) => self.tr("目录", "Folder"),
                quick::Target::Position(..) => self.tr("跳转", "Go to"),
                quick::Target::Tool(..) => self.tr("命令", "Command"),
            };
            let tooltip = entry.detail.clone();
            let target = entry.target.clone();
            return Some(
                h_flex()
                    .id(("quick-pick", row))
                    .test_support()
                    .role(Role::ListBoxOption)
                    .aria_selected(selected)
                    .aria_label(format!("{badge} {} · {}", entry.label, entry.detail))
                    .w_full()
                    .h(px(34.))
                    .px_2()
                    .gap_2()
                    .rounded_md()
                    .cursor_pointer()
                    .when(selected, |el| el.bg(p.selected).text_color(p.accent))
                    .when(!selected, |el| el.hover(move |el| el.bg(p.hover)))
                    .tooltip(move |w, cx| Tooltip::new(tooltip.clone()).build(w, cx))
                    .child(
                        div()
                            .max_w(px(if compact { 168. } else { 248. }))
                            .truncate()
                            .child(entry.label.clone()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(p.sub)
                            .text_size(px(12.))
                            .child(tail(entry.detail.clone(), if compact { 14 } else { 30 })),
                    )
                    .child(div().text_size(px(11.)).text_color(p.sub).child(badge))
                    .on_click(cx.listener(move |s, _, w, cx| s.choose_extra(target.clone(), w, cx)))
                    .into_any_element(),
            );
        }
        let id = *nav.results.get(row)?;
        let tab = self.tabs.iter().find(|tab| tab.id == id)?;
        let name = tab.name();
        let path = tab.doc.path.as_deref().unwrap_or(Path::new(""));
        let selected = row == nav.selected;
        // Keep the distinguishing prefix of a duplicate's hint visible.
        let folder = hints.get(path).cloned().or_else(|| {
            path.parent().map(|parent| {
                tail(
                    folder_label(parent, self.layout.root_paths()),
                    if compact { 14 } else { 32 },
                )
            })
        });
        let full = tab.doc.path.as_deref().map(display_path);
        let mut label = full.clone().unwrap_or_else(|| name.clone());
        if tab.dirty {
            label.push_str(self.tr(" · 未保存", " · Modified"));
        }
        Some(
            h_flex()
                .id(("pick-tab", id))
                .test_support()
                .role(Role::ListBoxOption)
                .aria_label(label)
                .aria_selected(selected)
                .w_full()
                .h(px(34.))
                .px_2()
                .gap_2()
                .rounded_md()
                .cursor_pointer()
                .when(selected, |row| row.bg(p.selected).text_color(p.accent))
                .when(!selected, |row| row.hover(move |row| row.bg(p.hover)))
                .when_some(full, |row, path| {
                    row.tooltip(move |w, cx| Tooltip::new(path.clone()).build(w, cx))
                })
                .child(icon(ui::file_icon(path)).text_color(ui::file_color(path, p)))
                .child(
                    div()
                        .max_w(px(if compact { 132. } else { 188. }))
                        .truncate()
                        .child(name),
                )
                .when(tab.dirty, |row| {
                    row.child(
                        div()
                            .size(px(6.))
                            .flex_shrink_0()
                            .rounded_full()
                            .bg(p.accent),
                    )
                })
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .truncate()
                        .text_color(p.sub)
                        .text_size(px(12.))
                        .children(folder),
                )
                .when(tab.id == self.tabs[self.layout.active].id, |row| {
                    row.child(
                        div()
                            .text_size(px(12.))
                            .text_color(p.sub)
                            .child(self.tr("当前", "Current")),
                    )
                })
                .when(selected, |row| row.child(icon("corner-down-left")))
                .on_click(cx.listener(move |s, _, w, cx| s.choose_tab(id, w, cx)))
                .into_any_element(),
        )
    }

    pub(super) fn render_navigator(
        &self,
        viewport: Size<Pixels>,
        p: Palette,
        cx: &mut Cx,
    ) -> impl IntoElement {
        let tight = viewport.height < px(390.);
        let compact = viewport.width < px(524.);
        let overlay = v_flex()
            .absolute()
            .inset_0()
            .occlude()
            .items_center()
            .pt(px(if tight { 40. } else { 88. }))
            .bg(rgba(0x0a182411));
        let Some(nav) = &self.navigator else {
            return overlay;
        };
        // During preedit, only the platform may replace the marked string.
        // Workspace editor handlers are deliberately absent from this layer.
        macro_rules! protect_mark {
            ($($action:ident),+) => {
                overlay$(.capture_action(cx.listener(|s, _: &input::$action, _, cx| {
                    if s.composing(cx) {
                        cx.stop_propagation();
                    }
                })))+
            };
        }
        let overlay = protect_mark!(
            Undo,
            Redo,
            Backspace,
            Delete,
            Cut,
            Paste,
            DeleteToBeginningOfLine,
            DeleteToEndOfLine,
            DeleteToNextWordEnd,
            DeleteToPreviousWordStart,
            IndentInline,
            OutdentInline
        )
        .capture_any_mouse_down(cx.listener(|s, _, w, cx| {
            if s.composing(cx) {
                w.prevent_default();
                cx.stop_propagation();
            }
        }))
        .capture_key_down(cx.listener(|s, event: &KeyDownEvent, _, cx| {
            let key = &event.keystroke;
            if !event.prefer_character_input
                && key.modifiers == Modifiers::default()
                && (key.key == "space" || matches!(key.key.as_bytes(), [b'0'..=b'9']))
                && s.composing(cx)
            {
                cx.stop_propagation();
            }
        }));
        let count = nav.results.len() + nav.quick.rows.len();
        let title = self.tr(
            "快速打开文件、跳转或执行命令",
            "Quick Open, Go to or Run Command",
        );
        let no_matches = if nav.quick.pending {
            self.tr("正在查找…", "Searching…")
        } else if nav.quick.limited {
            self.tr(
                "仅搜索了部分内容，未找到匹配项",
                "Partial search · No matches",
            )
        } else {
            self.tr("没有匹配项", "No matches")
        };
        // Focus stays in the filter, a sibling of the list. Announce the
        // selected result without moving focus away from text input.
        let announcement = nav
            .results
            .get(nav.selected)
            .and_then(|id| self.tabs.iter().find(|tab| tab.id == *id))
            .map_or_else(
                || {
                    nav.selected
                        .checked_sub(nav.results.len())
                        .and_then(|i| nav.quick.rows.get(i))
                        .map_or_else(
                            || no_matches.to_owned(),
                            |item| {
                                format!(
                                    "{} · {} · {} / {count}",
                                    item.label,
                                    item.detail,
                                    nav.selected + 1
                                )
                            },
                        )
                },
                |tab| {
                    let modified = if tab.dirty {
                        self.tr(" · 未保存", " · Modified")
                    } else {
                        ""
                    };
                    format!(
                        "{}{} · {} / {count}",
                        tab.display_location(),
                        modified,
                        nav.selected + 1
                    )
                },
            );
        let panel = v_flex()
            .id("tab-picker")
            .test_support()
            .role(Role::Dialog)
            .aria_label(title)
            .child(
                component::live_region::LiveRegion::new("tab-choice-live", announcement)
                    .absolute()
                    .size_0()
                    .overflow_hidden(),
            )
            .w((viewport.width - px(24.)).min(px(500.)))
            .rounded_lg()
            .overflow_hidden()
            .shadow_lg()
            .bg(p.paper)
            .text_color(p.ink)
            .border_1()
            .border_color(p.rule)
            .text_size(px(13.))
            .capture_action(cx.listener(|s, _: &input::MoveUp, _, cx| {
                cx.stop_propagation();
                s.move_choice(false, cx)
            }))
            .capture_action(cx.listener(|s, _: &input::MoveDown, _, cx| {
                cx.stop_propagation();
                s.move_choice(true, cx)
            }))
            .capture_action(cx.listener(|s, _: &input::Enter, w, cx| {
                cx.stop_propagation();
                if let Some(nav) = &s.navigator
                    && let Some(&id) = nav.results.get(nav.selected)
                {
                    s.choose_tab(id, w, cx);
                } else if let Some(nav) = &s.navigator
                    && let Some(item) = nav
                        .quick
                        .rows
                        .get(nav.selected.saturating_sub(nav.results.len()))
                {
                    s.choose_extra(item.target.clone(), w, cx);
                }
            }))
            .capture_action(cx.listener(|s, _: &input::Escape, w, cx| {
                cx.stop_propagation();
                s.dismiss_navigator(w, cx);
            }))
            .on_mouse_down_out(cx.listener(|s, _, w, cx| {
                w.prevent_default();
                cx.stop_propagation();
                s.dismiss_navigator(w, cx);
            }))
            .child(
                h_flex()
                    .h(px(44.))
                    .px_3()
                    .gap_2()
                    .border_b_1()
                    .border_color(p.rule)
                    .child(icon("search").text_color(p.accent))
                    .child(
                        div().min_w_0().flex_1().child(
                            Input::new(&nav.input)
                                .id("tab-filter")
                                .aria_label(title)
                                .cleanable(!nav.composing(cx))
                                .appearance(false)
                                .bordered(false)
                                .p_0()
                                .text_size(px(14.)),
                        ),
                    )
                    .child(
                        div()
                            .id("navigator-esc")
                            .role(Role::Button)
                            .aria_label(self.tr("取消", "Cancel"))
                            .aria_keyshortcuts("Escape")
                            .text_size(px(12.))
                            .text_color(p.sub)
                            .cursor_pointer()
                            .rounded_sm()
                            .border_1()
                            .border_color(p.rule)
                            .px_1()
                            .hover(move |el| el.bg(p.hover))
                            .child("Esc")
                            .on_click(cx.listener(|s, _, w, cx| s.dismiss_navigator(w, cx))),
                    ),
            );
        let footer = h_flex()
            .h(px(32.))
            .px_3()
            .text_color(p.sub)
            .bg(p.chrome)
            .text_size(px(12.));
        let panel = if count == 0 {
            panel.child(footer.child(no_matches))
        } else {
            let weak = cx.weak_entity();
            let list = uniform_list("tab-choices", count, move |range, _, cx| {
                weak.update(cx, |this, cx| {
                    // Filtering the list must not change a tab's caption.
                    let hints = this.tab_hints();
                    range
                        .filter_map(|row| this.choice_row(row, &hints, compact, p, cx))
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default()
            })
            .track_scroll(&nav.scroll)
            .h(px(34. * count.min(if tight { 4 } else { 6 }) as f32))
            .w_full();
            panel
                .child(
                    div()
                        .id("picker-results")
                        .role(Role::ListBox)
                        .aria_label(title)
                        .p_1()
                        .child(list),
                )
                .child(
                    footer
                        .child(if nav.quick.pending {
                            self.tr("正在查找…", "Searching…")
                        } else if nav.quick.limited {
                            self.tr("部分结果", "Partial results")
                        } else {
                            self.tr("↑ ↓  选择      Enter  确认", "↑ ↓  Select      Enter  Open")
                        })
                        .child(div().flex_1())
                        .child(format!("{} / {count}", nav.selected + 1)),
                )
        };
        overlay.child(panel)
    }
}

#[cfg(test)]
mod tests {
    use super::{Path, folder_label, rank, tail};

    #[test]
    fn folder_hints_show_the_workspace_and_only_its_descendants() {
        let root = Path::new("projects/Atlas");
        let nested = Path::new("projects/Atlas/archive");
        for roots in [[root, nested], [nested, root]] {
            assert_eq!(
                folder_label(Path::new("projects/Atlas/archive/2026"), roots),
                "archive/2026"
            );
        }
        assert_eq!(folder_label(root, Some(root)), "Atlas");
        assert_eq!(
            folder_label(Path::new("projects/Atlas/archive"), Some(root)),
            "Atlas/archive"
        );
        assert_eq!(
            folder_label(Path::new("projects/Atlas2"), Some(root)),
            "projects/Atlas2"
        );
        #[cfg(windows)]
        assert_eq!(
            folder_label(
                Path::new(r"C:\work\Atlas\archive"),
                Some(Path::new(r"\\?\C:\work\Atlas"))
            ),
            r"Atlas\archive"
        );
    }

    #[test]
    fn tab_rank_prefers_names_to_paths_and_matches_in_order() {
        assert_eq!(rank("README.md", None, "readme.md"), Some(0));
        assert_eq!(rank("Readme.md", None, "read"), Some(1));
        assert_eq!(rank("中文计划.txt", None, "计划"), Some(2));
        assert_eq!(rank("中文计划.txt", None, "中计t"), Some(3));
        assert_eq!(rank("中文计划.txt", None, "计中"), None);
        assert_eq!(
            rank(
                "readme.md",
                Some(Path::new(r"Notes\Today\readme.md")),
                "today/read"
            ),
            Some(4)
        );
        assert_eq!(tail("今天的计划".into(), 2), "…计划");
    }
}

#[cfg(all(test, feature = "ui-tests"))]
mod ui_tests {
    use crate::{Document, Layout, Saved, Snapshot, storage, ui_tests::Fixture};
    use gpui_kit::{
        AppContext, EntityInputHandler, Focusable, TestAppContext, px, size, test::TestWindowExt,
    };
    use std::{fs, path::Path, time::Duration};

    #[gpui_kit::test]
    fn switcher_preserves_search_focus_and_edits(cx: &mut TestAppContext) {
        let app = Fixture::new(cx, "first");
        app.shortcut(cx, "n");
        app.input(cx, "second");
        app.shortcut(cx, "f");
        app.input(cx, "sec");
        app.shortcut(cx, "p");
        app.input(cx, "no-such-tab");
        app.key(cx, "enter");
        cx.update_window(app.window.into(), |_, w, _| {
            assert_eq!(w.find("tab-filter").value(), Some("no-such-tab"));
        })
        .unwrap();
        app.key(cx, "escape");
        cx.update_window(app.window.into(), |_, w, _| {
            assert_eq!(w.find("rx-query").focused(), Some(true));
            assert_eq!(w.find("rx-query").value(), Some("sec"));
        })
        .unwrap();
        app.shortcut(cx, "p");
        app.key(cx, "up");
        app.key(cx, "enter");
        assert_eq!(app.text(cx), "first");
        app.shortcut(cx, "p");
        app.input(cx, "-1");
        app.key(cx, "enter");
        assert_eq!(app.text(cx), "second");
        app.shortcut(cx, "z");
        assert_eq!(app.text(cx), "");
    }

    #[gpui_kit::test]
    fn switcher_distinguishes_paths_at_minimum_size(cx: &mut TestAppContext) {
        let app = Fixture::with_snapshot(
            cx,
            Snapshot {
                version: 1,
                layout: Layout {
                    locale: "en-US".into(),
                    ..Layout::default()
                },
                tabs: ["alpha", "beta"]
                    .into_iter()
                    .map(|folder| Saved {
                        doc: Document {
                            path: Some(format!("projects/{folder}/src/todo.txt").into()),
                            ..Document::default()
                        },
                        draft: Some(folder.to_owned()),
                        position: (0, 0),
                    })
                    .collect(),
            },
        );
        cx.simulate_window_resize(app.window.into(), size(px(400.), px(300.)));
        app.render(cx);
        app.shortcut(cx, "p");
        app.input(cx, "BETA/src/to");
        cx.update_window(app.window.into(), |_, w, cx| {
            let state = app.view.read(cx);
            let id = state.tabs[1].id;
            assert_eq!(state.navigator.as_ref().unwrap().results, vec![id]);
            let hints = state.tab_hints();
            assert_eq!(hints[Path::new("projects/alpha/src/todo.txt")], "alpha/src");
            assert_eq!(hints[Path::new("projects/beta/src/todo.txt")], "beta/src");
            assert_eq!(
                w.find(("pick-tab", id)).label(),
                Some("projects/beta/src/todo.txt · Modified")
            );
            assert!(w.find("tab-picker").bounds().right() < px(400.));
            w.click(("pick-tab", id), cx);
        })
        .unwrap();
        app.render(cx);
        assert_eq!(app.text(cx), "beta");
        app.input(cx, "!");
        assert_eq!(app.text(cx), "!beta");
        app.key(cx, "f11");
        cx.update_window(app.window.into(), |_, w, _| {
            assert_eq!(
                w.find("focus-title").label(),
                Some("projects/beta/src/todo.txt")
            );
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn search_completion_cannot_send_switcher_input_to_the_editor(cx: &mut TestAppContext) {
        let app = Fixture::new(cx, "a a");
        app.shortcut(cx, "f");
        app.input(cx, "a");
        cx.update_window(app.window.into(), |_, w, cx| {
            w.dispatch_action(Box::new(crate::search::SelectMatches), cx);
            app.view.update(cx, |s, cx| s.show_navigator(w, cx));
        })
        .unwrap();
        cx.run_until_parked();
        app.render(cx);
        assert_eq!(app.selections(cx), vec![0..1, 2..3]);
        app.input(cx, "filter");
        assert_eq!(app.text(cx), "a a");
        cx.update_window(app.window.into(), |_, w, _| {
            assert_eq!(w.find("tab-filter").value(), Some("filter"))
        })
        .unwrap();
        app.key(cx, "escape");
        cx.update(|cx| assert!(app.view.read(cx).navigator.is_none()));
    }

    #[gpui_kit::test]
    fn switcher_respects_marked_input(cx: &mut TestAppContext) {
        let app = Fixture::new(cx, "unchanged");
        app.shortcut(cx, "p");
        let field = cx.update(|cx| app.view.read(cx).navigator.as_ref().unwrap().input.clone());
        cx.update_window(app.window.into(), |_, w, cx| {
            field.update(cx, |q, cx| {
                q.replace_and_mark_text_in_range(None, "wen", Some(3..3), w, cx)
            });
        })
        .unwrap();
        app.render(cx);
        for key in ["tab", "enter", "escape", "backspace", "space", "2"] {
            app.key(cx, key);
        }
        app.shortcut(cx, "n");
        cx.update_window(app.window.into(), |_, w, cx| {
            let s = app.view.read(cx);
            assert!(s.composing(cx));
            assert_eq!(s.tabs.len(), 1);
            assert!(field.focus_handle(cx).is_focused(w));
            assert_eq!(field.read(cx).value().as_ref(), "wen");
            field.update(cx, |q, cx| q.replace_text_in_range(None, "文", w, cx));
        })
        .unwrap();
        app.key(cx, "escape");
        assert_eq!(app.text(cx), "unchanged");
        cx.update(|cx| assert!(app.view.read(cx).navigator.is_none()));
    }

    fn save_all_during_switcher_preedit(cx: &mut TestAppContext, dir: &Path) -> Fixture {
        let first = dir.join("first.txt");
        let next = dir.join("next.txt");
        fs::write(&first, "before").unwrap();
        fs::write(&next, "before").unwrap();
        let app = Fixture::with_tab(cx, storage::read(&first).unwrap().0, Some("first".into()));
        cx.update_window(app.window.into(), |_, w, cx| {
            app.view.update(cx, |s, cx| {
                s.append(
                    storage::read(&next).unwrap().0,
                    "next".into(),
                    true,
                    None,
                    w,
                    cx,
                );
                s.append(Document::default(), "草稿".into(), true, None, w, cx);
                s.save_all(w, cx);
                assert!(s.tabs[0].saving);
                s.show_navigator(w, cx);
                let field = &s.navigator.as_ref().unwrap().input;
                field.update(cx, |q, cx| {
                    q.replace_and_mark_text_in_range(None, "wen", Some(3..3), w, cx)
                });
            });
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(fs::read(&first).unwrap(), b"first");
        assert_eq!(fs::read(&next).unwrap(), b"next");
        app
    }

    #[gpui_kit::test]
    fn switcher_preedit_preserves_save_all_and_draft_checkpoints(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let app = save_all_during_switcher_preedit(cx, dir.path());
        let untitled = dir.path().join("new.txt");
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        cx.update_window(app.window.into(), |_, w, cx| {
            app.view.update(cx, |s, cx| {
                assert!(s.composing(cx) && !s.native_dialog && s.pending_save.is_none());
                assert!(!s.flush(cx));
                let saved = s.store.load().unwrap();
                assert!(saved.tabs[..2].iter().all(|t| t.draft.is_none()));
                assert_eq!(saved.tabs[2].draft.as_deref(), Some("草稿"));
                let field = &s.navigator.as_ref().unwrap().input;
                assert!(field.focus_handle(cx).is_focused(w));
                assert_eq!(field.read(cx).value().as_ref(), "wen");
                field.update(cx, |q, cx| q.replace_text_in_range(None, "文", w, cx));
            });
        })
        .unwrap();
        cx.executor().advance_clock(Duration::from_millis(200));
        cx.run_until_parked();
        cx.update(|cx| assert!(app.view.read(cx).native_dialog));
        cx.simulate_new_path_selection(|_| Some(untitled.clone()));
        cx.run_until_parked();
        assert_eq!(fs::read_to_string(untitled).unwrap(), "草稿");
        cx.update(|cx| {
            let s = app.view.read(cx);
            assert!(s.tabs.iter().all(|t| !t.dirty && !t.saving));
            assert_eq!(s.navigator.as_ref().unwrap().committed.as_ref(), "文");
        });
    }

    #[gpui_kit::test]
    fn switcher_cancel_rechecks_the_queued_draft_before_save_as(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let app = save_all_during_switcher_preedit(cx, dir.path());
        cx.update_window(app.window.into(), |_, w, cx| {
            app.view.update(cx, |s, cx| {
                assert!(s.composing(cx) && !s.native_dialog && s.notice.is_none());
                let field = &s.navigator.as_ref().unwrap().input;
                field.update(cx, |q, cx| {
                    q.replace_and_mark_text_in_range(None, "", None, w, cx)
                });
                s.dismiss_navigator(w, cx);
                s.activate(2, w, cx);
                s.tabs[2].editor.update(cx, |e, cx| e.insert("新", w, cx));
            });
        })
        .unwrap();
        cx.executor().advance_clock(Duration::from_millis(200));
        cx.run_until_parked();
        assert_eq!(app.text(cx), "新草稿");
        cx.update(|cx| {
            let s = app.view.read(cx);
            assert!(s.notice.is_some() && !s.native_dialog && s.pending_save.is_none());
            assert!(s.tabs[2].dirty && !s.tabs[2].saving);
        });
    }
}
