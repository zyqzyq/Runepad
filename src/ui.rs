use super::*;
use crate::menus::Panel;
use component::menu::{ContextMenuExt, DropdownMenu};
use component::{
    Icon, Sizable,
    button::{Button, ButtonVariants},
    h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder;

gpui_kit::actions!(
    runepad,
    [
        New,
        Open,
        Folder,
        Save,
        SaveAs,
        Close,
        NextTab,
        PrevTab,
        Sidebar,
        Wrap,
        Appearance,
        SaveAll,
        Comment,
        ZoomIn,
        ZoomOut,
        ResetZoom,
        Quit,
        Preferences,
        ClearRecent,
        CloseFolder,
        FindNext,
        FindPrevious
    ]
);

pub(super) fn bind(cx: &mut App) {
    let scope = Some("Runepad");
    macro_rules! primary {
        ($key:literal,&$action:expr) => {
            KeyBinding::new(
                if cfg!(target_os = "macos") {
                    concat!("cmd-", $key)
                } else {
                    concat!("ctrl-", $key)
                },
                $action,
                scope,
            )
        };
    }
    cx.bind_keys([
        primary!("n", &New),
        primary!("o", &Open),
        primary!("shift-o", &Folder),
        primary!("s", &Save),
        primary!("shift-s", &SaveAs),
        primary!("alt-s", &SaveAll),
        primary!("w", &Close),
        primary!("b", &Sidebar),
        primary!("/", &Comment),
        primary!("=", &ZoomIn),
        primary!("-", &ZoomOut),
        primary!("0", &ResetZoom),
        primary!("shift-alt-l", &Appearance),
        primary!("f", &component::input::Search),
        primary!(",", &Preferences),
        primary!("g", &FindNext),
        primary!("shift-g", &FindPrevious),
        primary!("r", &component::input::Replace),
        primary!("q", &Quit),
        KeyBinding::new("f3", FindNext, scope),
        KeyBinding::new("shift-f3", FindPrevious, scope),
        KeyBinding::new("ctrl-tab", NextTab, scope),
        KeyBinding::new("ctrl-shift-tab", PrevTab, scope),
        KeyBinding::new("alt-z", Wrap, scope),
    ]);
}

#[derive(Clone, Copy)]
pub(super) struct Palette {
    pub chrome: Hsla,
    pub rule: Hsla,
    pub sub: Hsla,
    pub hover: Hsla,
    pub selected: Hsla,
    pub accent: Hsla,
    pub folder: Hsla,
}

impl Palette {
    pub fn new(cx: &App) -> Self {
        let dark = cx.theme().is_dark();
        let c = |light, night| Hsla::from(rgb(if dark { night } else { light }));
        Self {
            chrome: c(0xf6f8fb, 0x1b1e24),
            rule: c(0xdfe4ec, 0x303641),
            sub: c(0x546477, 0xaab6c8),
            hover: c(0xe7ecf3, 0x303642),
            selected: c(0xdfebff, 0x213c61),
            accent: c(0x185dc7, 0x84b6ff),
            folder: c(0xad7313, 0xf5bd67),
        }
    }
}

pub(super) fn icon(name: &'static str) -> Icon {
    Icon::default()
        .path(format!("icons/{name}.svg"))
        .size(px(15.))
}

pub(super) fn tool(id: &'static str, glyph: &'static str, hint: &'static str) -> Button {
    Button::new(id)
        .ghost()
        .small()
        .icon(icon(glyph))
        .tooltip(hint)
}

pub(super) fn file_icon(path: &Path) -> &'static str {
    match language(Some(path)) {
        "text" | "markdown" => "file-text",
        "json" | "toml" | "yaml" => "braces",
        _ => "file-code",
    }
}

pub(super) fn file_color(path: &Path, p: Palette) -> Hsla {
    match file_icon(path) {
        "braces" => p.folder,
        "file-code" => p.accent,
        _ => p.sub,
    }
}

impl Workspace {
    fn toggle_sidebar(&mut self, cx: &mut Cx) {
        self.layout.collapsed = !self.layout.collapsed;
        self.schedule(cx);
        cx.notify();
    }

    fn toggle_wrap(&mut self, w: &mut Window, cx: &mut Cx) {
        self.layout.wrap = !self.layout.wrap;
        for tab in &self.tabs {
            tab.editor
                .update(cx, |s, cx| s.set_soft_wrap(self.layout.wrap, w, cx));
        }
        self.schedule(cx);
        cx.notify();
    }

    fn cycle_theme(&mut self, w: &mut Window, cx: &mut Cx) {
        self.layout.mode = match self.layout.mode {
            Mode::System => Mode::Light,
            Mode::Light => Mode::Dark,
            Mode::Dark => Mode::System,
        };
        self.apply_theme(w, cx);
        self.schedule(cx);
        cx.notify();
    }

    fn title_bar(&self, width: Pixels, p: Palette, cx: &mut Cx) -> impl IntoElement {
        let compact = width < px(865.);
        let narrow = width < px(660.);
        let glyph = match self.layout.mode {
            Mode::System => "monitor",
            Mode::Light => "sun",
            Mode::Dark => "moon",
        };
        let hint = self.tr(
            "切换主题  Ctrl+Alt+Shift+L",
            "Switch Theme  Ctrl+Alt+Shift+L",
        );
        let menu = |id: &'static str, label: &'static str, panel| {
            Button::new(id)
                .ghost()
                .small()
                .label(label)
                .dropdown_menu(self.menu(panel, cx))
        };
        TitleBar::new()
            .on_close_window(cx.listener(|s, _, w, cx| {
                s.record_bounds(w);
                if s.flush(cx) {
                    w.remove_window()
                }
            }))
            .bg(p.chrome)
            .h(px(40.))
            .border_b_1()
            .border_color(p.rule)
            .child(
                h_flex()
                    .flex_1()
                    .gap_1()
                    .pr_3()
                    .when(!narrow, |bar| {
                        bar.child(icon("notebook-pen").size(px(19.)).text_color(p.accent))
                            .child(
                                div()
                                    .text_size(px(14.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .mr_2()
                                    .child("Runepad"),
                            )
                    })
                    .child(menu("file", self.tr("文件", "File"), Panel::File))
                    .child(menu("edit", self.tr("编辑", "Edit"), Panel::Edit))
                    .child(menu("view", self.tr("视图", "View"), Panel::View))
                    .child(menu("format", self.tr("格式", "Format"), Panel::Format))
                    .when(!compact, |bar| {
                        bar.child(div().h(px(16.)).w(px(1.)).mx_1().bg(p.rule))
                            .child(
                                tool(
                                    "sidebar",
                                    "panel-left",
                                    self.tr("资源管理器  Ctrl+B", "Explorer  Ctrl+B"),
                                )
                                .on_click(cx.listener(|s, _, _, cx| s.toggle_sidebar(cx))),
                            )
                            .child(
                                tool(
                                    "open",
                                    "folder-open",
                                    self.tr("打开文件  Ctrl+O", "Open  Ctrl+O"),
                                )
                                .on_click(cx.listener(|s, _, w, cx| s.pick(w, cx))),
                            )
                            .child(
                                tool("save", "save", self.tr("保存  Ctrl+S", "Save  Ctrl+S"))
                                    .on_click(cx.listener(|s, _, w, cx| {
                                        s.save(s.layout.active, false, false, w, cx)
                                    })),
                            )
                            .child(
                                tool("find", "search", self.tr("查找  Ctrl+F", "Find  Ctrl+F"))
                                    .on_click(cx.listener(|s, _, w, cx| {
                                        s.find(false, false, false, w, cx)
                                    })),
                            )
                            .child(
                                tool(
                                    "replace",
                                    "replace",
                                    self.tr("替换  Ctrl+R", "Replace  Ctrl+R"),
                                )
                                .on_click(
                                    cx.listener(|s, _, w, cx| s.find(true, false, false, w, cx)),
                                ),
                            )
                    })
                    .child(div().flex_1())
                    .child(
                        tool("settings", "settings-2", self.tr("设置", "Settings"))
                            .on_click(cx.listener(|s, _, w, cx| s.settings_dialog(w, cx))),
                    )
                    .when(!narrow, |bar| {
                        bar.child(
                            tool(
                                "wrap",
                                "text-wrap",
                                self.tr("自动换行  Alt+Z", "Wrap  Alt+Z"),
                            )
                            .on_click(cx.listener(|s, _, w, cx| s.toggle_wrap(w, cx))),
                        )
                        .child(
                            tool("mode", glyph, hint)
                                .on_click(cx.listener(|s, _, w, cx| s.cycle_theme(w, cx))),
                        )
                    }),
            )
    }

    fn tabs(&self, p: Palette, cx: &mut Cx) -> impl IntoElement {
        let background = cx.theme().background;
        let strip =
            h_flex()
                .id("tabs")
                .role(Role::TabList)
                .aria_label(self.tr("打开的文档", "Open documents"))
                .track_scroll(&self.tab_scroll)
                .overflow_x_scroll()
                .h_full()
                .min_w_0()
                .children(self.tabs.iter().enumerate().map(|(i, tab)| {
                    let active = i == self.layout.active;
                    let id = tab.id;
                    let name = tab.name();
                    let path = tab.doc.path.as_deref().unwrap_or(Path::new(""));
                    h_flex()
                        .id(("tab", tab.id))
                        .role(Role::Tab)
                        .aria_label(if tab.dirty {
                            format!("{} · {}", name, self.tr("未保存", "Modified"))
                        } else {
                            name.clone()
                        })
                        .aria_selected(active)
                        .focusable()
                        .tab_stop(true)
                        .focus_visible(move |s| s.bg(p.selected))
                        .h_full()
                        .flex_shrink_0()
                        .px_3()
                        .gap_2()
                        .cursor_pointer()
                        .border_r_1()
                        .border_color(p.rule)
                        .when(active, |el| el.bg(background))
                        .when(!active, |el| {
                            el.text_color(p.sub).hover(move |el| el.bg(p.hover))
                        })
                        .on_click(cx.listener(move |s, _, w, cx| s.activate(i, w, cx)))
                        .on_mouse_down(
                            MouseButton::Middle,
                            cx.listener(move |s, _, w, cx| s.request_close(i, w, cx)),
                        )
                        .on_drag(DraggedTab(id, name.clone()), |value, _, _, cx| {
                            cx.new(|_| value.clone())
                        })
                        .drag_over::<DraggedTab>(move |el, _, _, _| el.bg(p.selected))
                        .on_drop(cx.listener(move |s, drag: &DraggedTab, _, cx| {
                            s.reorder_tab(drag.0, id, cx)
                        }))
                        .child(icon(file_icon(path)).text_color(file_color(path, p)))
                        .child(div().max_w(px(186.)).truncate().child(name))
                        .when(tab.dirty, |el| {
                            el.child(div().size(px(6.)).rounded_full().bg(p.accent))
                        })
                        .child(
                            h_flex()
                                .id(("close", tab.id))
                                .role(Role::Button)
                                .aria_label(format!("{} {}", self.tr("关闭", "Close"), tab.name()))
                                .focusable()
                                .tab_stop(true)
                                .focus_visible(move |s| s.bg(p.rule))
                                .size(px(18.))
                                .rounded_sm()
                                .justify_center()
                                .text_color(p.sub)
                                .hover(move |el| el.bg(p.rule))
                                .child(icon("x").size(px(13.)))
                                .on_click(cx.listener(move |s, _, w, cx| {
                                    cx.stop_propagation();
                                    s.request_close(i, w, cx)
                                })),
                        )
                        .when(active, |el| {
                            el.child(
                                div()
                                    .absolute()
                                    .top_0()
                                    .left_0()
                                    .right_0()
                                    .h(px(2.))
                                    .bg(p.accent),
                            )
                        })
                        .context_menu(self.menu(Panel::Tab(id), cx))
                }));
        let (left, right) = self.tab_arrows;
        let scroll = self.tab_scroll.clone();
        let owner = cx.weak_entity();
        let arrows = h_flex()
            .flex_shrink_0()
            .on_children_prepainted(move |bounds, _, cx| {
                // The strip has now laid out and clamped its offset. Account
                // for the space the buttons themselves occupy, so they also
                // disappear when the tabs would fit without them.
                let width: Pixels = bounds.iter().map(|b| b.size.width).sum();
                let max = scroll.max_offset().x;
                let offset = scroll.offset().x;
                let overflow = max > width + px(1.);
                let next = (
                    overflow && offset < px(0.),
                    overflow && max + offset > px(1.),
                );
                if next != (left, right) {
                    let owner = owner.clone();
                    cx.defer(move |cx| {
                        let _ = owner.update(cx, |s, cx| {
                            if !left && !right && next.0 {
                                // Keep the active tab in view as the strip narrows.
                                s.tab_scroll.scroll_to_item(s.layout.active);
                            }
                            s.tab_arrows = next;
                            cx.notify();
                        });
                    });
                }
            })
            .when(left, |el| {
                el.child(
                    tool(
                        "previous",
                        "chevron-left",
                        self.tr("向左滚动", "Scroll Left"),
                    )
                    .on_click(cx.listener(|s, _, _, cx| s.scroll_tabs(false, cx))),
                )
            })
            .when(right, |el| {
                el.child(
                    tool("next", "chevron-right", self.tr("向右滚动", "Scroll Right"))
                        .on_click(cx.listener(|s, _, _, cx| s.scroll_tabs(true, cx))),
                )
            });
        h_flex()
            .h(px(39.))
            .flex_shrink_0()
            .border_b_1()
            .border_color(p.rule)
            .bg(p.chrome)
            .text_size(px(13.))
            .child(strip)
            .child(
                tool("add", "plus", self.tr("新建  Ctrl+N", "New  Ctrl+N"))
                    .on_click(cx.listener(|s, _, w, cx| s.new_tab(w, cx))),
            )
            .child(div().flex_1())
            .child(arrows)
    }

    fn scroll_tabs(&self, forward: bool, cx: &mut Cx) {
        let amount = (self.tab_scroll.bounds().size.width * 0.7).max(px(160.));
        let mut offset = self.tab_scroll.offset();
        offset.x = (offset.x + if forward { -amount } else { amount })
            .clamp(-self.tab_scroll.max_offset().x, px(0.));
        self.tab_scroll.set_offset(offset);
        cx.notify();
    }

    pub(super) fn reorder_tab(&mut self, source: usize, target: usize, cx: &mut Cx) {
        if source == target || self.composing(cx) {
            return;
        }
        if let (Some(from), Some(to)) = (
            self.tabs.iter().position(|t| t.id == source),
            self.tabs.iter().position(|t| t.id == target),
        ) {
            let active = self.tabs[self.layout.active].id;
            let moved = self.tabs.remove(from);
            self.tabs.insert(to, moved);
            self.layout.active = self.tabs.iter().position(|t| t.id == active).unwrap_or(to);
            self.tab_scroll.scroll_to_item(to);
            self.schedule(cx);
            cx.notify();
        }
    }

    pub(super) fn step(&mut self, forward: bool, w: &mut Window, cx: &mut Cx) {
        let n = self.tabs.len();
        self.activate(
            (self.layout.active + if forward { 1 } else { n - 1 }) % n,
            w,
            cx,
        );
    }

    fn status(&self, p: Palette, cx: &mut Cx) -> impl IntoElement {
        let t = &self.tabs[self.layout.active];
        let state = t.editor.read(cx);
        let pos = state.cursor_position();
        let big = t.doc.large_on_disk || state.text().len() >= LARGE;
        let words = t
            .words
            .map(|n| format!("{n} {}", self.tr("词", "words")))
            .unwrap_or("…".into());
        let label = if t.placeholder() {
            self.tr("未加载 · 只读", "Unavailable · Read only")
        } else if t.saving {
            self.tr("正在保存", "Saving")
        } else if t.dirty {
            self.tr("未保存", "Modified")
        } else if t.doc.path.is_some() {
            self.tr("已保存", "Saved")
        } else {
            self.tr("新文档", "New")
        };
        h_flex()
            .id("editor-status")
            .overflow_x_scroll()
            .flex_shrink_0()
            .h(px(27.))
            .border_t_1()
            .border_color(p.rule)
            .bg(p.chrome)
            .px_3()
            .gap_3()
            .text_size(px(12.))
            .text_color(p.sub)
            .child(
                h_flex()
                    .gap_1()
                    .child(
                        icon(if t.placeholder() {
                            "circle-alert"
                        } else if t.dirty {
                            "pen-line"
                        } else {
                            "check"
                        })
                        .size(px(13.))
                        .text_color(p.accent),
                    )
                    .child(label),
            )
            .when(t.doc.over_open_limit, |el| {
                el.child(div().text_color(p.folder).child(self.tr(
                    "超过 10 MiB，关闭后可能无法重开",
                    "Over 10 MiB, may not reopen after closing",
                )))
            })
            .when(big && !t.doc.over_open_limit, |el| {
                el.child(
                    div()
                        .text_color(p.folder)
                        .child(self.tr("大文件 · 纯文本", "Large file · Plain text")),
                )
            })
            .child(div().flex_1())
            .child(format!(
                "{} {}, {} {}",
                self.tr("行", "Ln"),
                pos.line + 1,
                self.tr("列", "Col"),
                pos.character + 1
            ))
            .child(words)
            .child(t.doc.encoding.clone())
            .child(t.doc.eol.clone())
            .when(self.layout.wrap, |el| el.child(self.tr("自动换行", "Wrap")))
            .child(
                div()
                    .text_color(p.accent)
                    .child(state.language_name().to_uppercase()),
            )
    }
}

impl Render for Workspace {
    fn render(&mut self, w: &mut Window, cx: &mut Cx) -> impl IntoElement {
        let p = Palette::new(cx);
        let root = v_flex()
            .id("runepad")
            .size_full()
            .overflow_hidden()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .text_size(px(14.));
        let Some(tab) = self.tabs.get(self.layout.active) else {
            return root.items_center().justify_center().child("Runepad");
        };
        let editor = component::input::Editor::new(&tab.editor)
            .readonly(tab.placeholder())
            .bordered(false)
            .appearance(false)
            .font_family(self.editor_font.clone())
            .text_size(px(self.layout.font_size as f32))
            .px_2()
            .py_2()
            .h(relative(1.))
            .aria_label(self.tr("编辑区", "Editor"));
        let body = v_flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .when(self.store().is_some(), |el| el.child(self.tabs(p, cx)))
            .when_some(tab.search.as_ref().filter(|p| p.visible()), |el, panel| {
                el.child(self.search_bar(panel, cx))
            })
            .when_some(self.notice.clone(), |el, msg| {
                el.child(
                    h_flex()
                        .bg(p.selected)
                        .px_3()
                        .py_1()
                        .gap_2()
                        .child(icon("circle-alert"))
                        .child(
                            div()
                                .id("notice-text")
                                .min_w_0()
                                .flex_1()
                                .max_h(px(124.))
                                .overflow_scroll()
                                .child(msg),
                        )
                        .child(
                            tool("dismiss", "x", self.tr("关闭提示", "Dismiss")).on_click(
                                cx.listener(|s, _, _, cx| {
                                    s.notice = None;
                                    cx.notify();
                                }),
                            ),
                        ),
                )
            })
            .child(
                div()
                    .key_context("RunepadBody")
                    .min_h_0()
                    .flex_1()
                    .child(editor),
            );
        // Kit blocks native input in read-only mode. Workspace commands can
        // also edit programmatically (line operations, comments and replace).
        let root = root
            .key_context("Runepad")
            .when(!tab.placeholder(), |root| {
                self.search_keys(root, cx)
                    .on_action(cx.listener(|s, _: &Comment, w, cx| s.comment(w, cx)))
            })
            .on_action(cx.listener(|s, _: &Preferences, w, cx| s.settings_dialog(w, cx)))
            .on_action(cx.listener(|s, _: &Wrap, w, cx| s.toggle_wrap(w, cx)))
            .on_action(cx.listener(|s, _: &Appearance, w, cx| s.cycle_theme(w, cx)))
            .on_action(cx.listener(|s, _: &ZoomIn, _, cx| s.zoom(1, cx)))
            .on_action(cx.listener(|s, _: &ZoomOut, _, cx| s.zoom(-1, cx)))
            .on_action(cx.listener(|s, _: &ResetZoom, _, cx| s.zoom(0, cx)));
        // Bind only editor actions and explicit single-target save/close.
        // Regular file actions, recent menus, tab commands and drops stay below.
        #[cfg(windows)]
        if self.store().is_none() {
            return root
                .on_action(cx.listener(|s, _: &Save, w, cx| s.save_restricted(w, cx)))
                .on_action(cx.listener(|s, _: &Close, w, cx| s.close_restricted(w, cx)))
                .on_action(cx.listener(|s, _: &Quit, w, cx| s.close_restricted(w, cx)))
                .child(
                    h_flex()
                        .gap_2()
                        .p_2()
                        .child(
                            tool("save", "save", self.tr("保存  Ctrl+S", "Save  Ctrl+S"))
                                .on_click(cx.listener(|s, _, w, cx| s.save_restricted(w, cx))),
                        )
                        .child(
                            Button::new("edit")
                                .ghost()
                                .small()
                                .label(self.tr("编辑", "Edit"))
                                .dropdown_menu(self.menu(Panel::Edit, cx)),
                        )
                        .child(
                            tool(
                                "settings",
                                "settings-2",
                                self.tr("临时设置", "Temporary Settings"),
                            )
                            .on_click(cx.listener(|s, _, w, cx| s.settings_dialog(w, cx))),
                        )
                        .child(self.tr(
                            "管理员 · 仅限原目标",
                            "Administrator · Original destination only",
                        )),
                )
                .child(body)
                .child(self.status(p, cx));
        }
        root.on_action(
            cx.listener(|s, a: &menus::OpenRecent, w, cx| s.open_recent(a.0.clone(), w, cx)),
        )
        .on_action(cx.listener(|s, _: &ClearRecent, _, cx| s.clear_recent(cx)))
        .on_action(cx.listener(|s, _: &CloseFolder, _, cx| s.close_folder(cx)))
        .on_action(cx.listener(|s, _: &New, w, cx| s.new_tab(w, cx)))
        .on_action(cx.listener(|s, _: &Open, w, cx| s.pick(w, cx)))
        .on_action(cx.listener(|s, _: &Folder, w, cx| s.pick_folder(w, cx)))
        .on_action(cx.listener(|s, _: &Save, w, cx| s.save(s.layout.active, false, false, w, cx)))
        .on_action(cx.listener(|s, _: &SaveAs, w, cx| s.save(s.layout.active, true, false, w, cx)))
        .on_action(cx.listener(|s, _: &Close, w, cx| s.request_close(s.layout.active, w, cx)))
        .on_action(cx.listener(|s, _: &NextTab, w, cx| s.step(true, w, cx)))
        .on_action(cx.listener(|s, _: &PrevTab, w, cx| s.step(false, w, cx)))
        .on_action(cx.listener(|s, _: &Sidebar, _, cx| s.toggle_sidebar(cx)))
        .on_action(cx.listener(|s, _: &SaveAll, w, cx| s.save_all(w, cx)))
        .on_action(cx.listener(|s, _: &Quit, w, cx| {
            s.record_bounds(w);
            if s.flush(cx) {
                w.remove_window()
            }
        }))
        .on_drop(
            cx.listener(|s, paths: &ExternalPaths, w, cx| s.open(paths.paths().to_vec(), w, cx)),
        )
        .child(self.title_bar(w.viewport_size().width, p, cx))
        .child(
            h_flex()
                .items_stretch()
                .min_h_0()
                .flex_1()
                .w_full()
                .when(!self.layout.collapsed, |el| {
                    el.child(self.sidebar(w.viewport_size().width, cx))
                })
                .child(body),
        )
        .child(self.status(p, cx))
    }
}

#[derive(Clone)]
struct DraggedTab(usize, String);
impl Render for DraggedTab {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .rounded_md()
            .shadow_sm()
            .px_3()
            .py_2()
            .child(self.1.clone())
    }
}
