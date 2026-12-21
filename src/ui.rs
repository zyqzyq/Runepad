use super::*;
use crate::menus::Panel;
use component::menu::{ContextMenuExt, DropdownMenu, PopupMenu};
use component::popover::Popover;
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
        primary!("shift-l", &Appearance),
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
    match language(Some(path), 0) {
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

    fn find(&mut self, replace: bool, cx: &mut Cx) {
        self.tabs[self.layout.active]
            .editor
            .update(cx, |s, cx| s.open_search(replace, cx));
    }

    fn find_match(&mut self, forward: bool, cx: &mut Cx) {
        if self.composing(cx) {
            return;
        }
        self.tabs[self.layout.active]
            .editor
            .update(cx, |state, cx| {
                let session = state.search_session();
                if session.query.is_empty() {
                    state.open_search(false, cx);
                    return;
                }
                let open = session.open;
                let found = if forward {
                    state.next_search_match(cx)
                } else {
                    state.previous_search_match(cx)
                };
                if !open && let Some(range) = found {
                    state.set_selected_range(range, cx);
                }
                cx.notify();
            });
    }

    // The gear and keyboard shortcut share the same menu and dismissal path.
    // Keep its entity only while open so the next invocation rebuilds checks.
    fn settings_button(&self, visible: Entity<bool>, cx: &Cx) -> Popover {
        let build = self.menu(Panel::Settings, cx);
        Popover::new("settings-popup")
            .appearance(false)
            .overlay_closable(false)
            .anchor(Anchor::TopRight)
            .trigger(tool("settings", "settings-2", self.tr("设置", "Settings")))
            .open(*visible.read(cx))
            .on_open_change(move |open, _, cx| {
                visible.update(cx, |shown, cx| {
                    *shown = *open;
                    cx.notify();
                });
            })
            .content(move |_, w, cx| {
                let popover = cx.weak_entity();
                let retained = w.use_keyed_state("settings-choices", cx, |w, cx| {
                    let menu = PopupMenu::build(w, cx, &build);
                    w.subscribe(&menu, cx, move |_, _: &DismissEvent, w, cx| {
                        let _ = popover.update(cx, |state, cx| state.dismiss(w, cx));
                    })
                    .detach();
                    let focus = menu.focus_handle(cx);
                    w.defer(cx, move |w, cx| focus.focus(w, cx));
                    menu
                });
                retained.read(cx).clone()
            })
    }

    fn title_bar(
        &self,
        compact: bool,
        p: Palette,
        settings: Entity<bool>,
        cx: &mut Cx,
    ) -> impl IntoElement {
        let glyph = match self.layout.mode {
            Mode::System => "monitor",
            Mode::Light => "sun",
            Mode::Dark => "moon",
        };
        let hint = self.tr("切换主题  Ctrl+Shift+L", "Switch Theme  Ctrl+Shift+L");
        let menu = |id: &'static str, label: &'static str, panel| {
            Button::new(id)
                .ghost()
                .small()
                .label(label)
                .dropdown_menu(self.menu(panel, cx))
        };
        TitleBar::new()
            .on_close_window(cx.listener(|s, _, w, cx| {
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
                    .child(icon("notebook-pen").size(px(19.)).text_color(p.accent))
                    .child(
                        div()
                            .text_size(px(14.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .mr_2()
                            .child("Runepad"),
                    )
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
                                    .on_click(cx.listener(|s, _, _, cx| s.find(false, cx))),
                            )
                            .child(
                                tool(
                                    "replace",
                                    "replace",
                                    self.tr("替换  Ctrl+R", "Replace  Ctrl+R"),
                                )
                                .on_click(cx.listener(|s, _, _, cx| s.find(true, cx))),
                            )
                    })
                    .child(div().flex_1())
                    .child(self.settings_button(settings, cx))
                    .child(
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
                    ),
            )
    }

    fn tabs(&self, p: Palette, cx: &mut Cx) -> impl IntoElement {
        let background = cx.theme().background;
        let strip = h_flex()
            .id("tabs")
            .track_scroll(&self.tab_scroll)
            .overflow_x_scroll()
            .h_full()
            .min_w_0()
            .children(self.tabs.iter().enumerate().map(|(i, tab)| {
                let active = i == self.layout.active;
                let id = tab.id;
                let name = if tab.doc.path.is_none() {
                    format!("{} {}", self.tr("未命名", "Untitled"), id)
                } else {
                    tab.name()
                };
                let path = tab.doc.path.as_deref().unwrap_or(Path::new(""));
                h_flex()
                    .id(("tab", tab.id))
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
                    .on_drop(cx.listener(move |s, drag: &DraggedTab, w, cx| {
                        if s.composing(cx) {
                            return;
                        }
                        if let (Some(from), Some(to)) = (
                            s.tabs.iter().position(|t| t.id == drag.0),
                            s.tabs.iter().position(|t| t.id == id),
                        ) {
                            let moved = s.tabs.remove(from);
                            s.tabs.insert(to, moved);
                            s.activate(to, w, cx);
                        }
                    }))
                    .child(icon(file_icon(path)).text_color(file_color(path, p)))
                    .child(div().max_w(px(186.)).truncate().child(name))
                    .when(tab.dirty, |el| {
                        el.child(div().size(px(6.)).rounded_full().bg(p.accent))
                    })
                    .child(
                        h_flex()
                            .id(("close", tab.id))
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
            .when(self.tabs.len() > 3, |el| {
                el.child(
                    tool(
                        "previous",
                        "chevron-left",
                        self.tr("上一标签", "Previous Tab"),
                    )
                    .on_click(cx.listener(|s, _, w, cx| s.step(false, w, cx))),
                )
                .child(
                    tool("next", "chevron-right", self.tr("下一标签", "Next Tab"))
                        .on_click(cx.listener(|s, _, w, cx| s.step(true, w, cx))),
                )
            })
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
        let big = state.text().len() >= LARGE && state.language_name().as_ref() == "text";
        let words = t
            .words
            .map(|n| format!("{n} {}", self.tr("词", "words")))
            .unwrap_or("…".into());
        let label = if t.saving {
            self.tr("正在保存", "Saving")
        } else if t.dirty {
            self.tr("未保存", "Modified")
        } else if t.doc.path.is_some() {
            self.tr("已保存", "Saved")
        } else {
            self.tr("新文档", "New")
        };
        h_flex()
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
                        icon(if t.dirty { "pen-line" } else { "check" })
                            .size(px(13.))
                            .text_color(p.accent),
                    )
                    .child(label),
            )
            .when(big, |el| {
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
            .bordered(false)
            .appearance(false)
            .font_family(self.layout.font_family.clone())
            .text_size(px(self.layout.font_size as f32))
            .px_2()
            .py_2()
            .h(relative(1.))
            .aria_label(self.tr("编辑区", "Editor"));
        let settings = w.use_keyed_state("settings-visible", cx, |_, _| false);
        let visible = settings.clone();
        root.key_context("Runepad")
            .on_action(cx.listener(|s, _: &crate::search::RegexFind, w, cx| s.show_regex(w, cx)))
            .on_action(
                cx.listener(|s, _: &crate::search::SelectMatches, w, cx| s.select_matches(w, cx)),
            )
            .on_action(move |_: &Preferences, _, cx| {
                visible.update(cx, |open, cx| {
                    *open = true;
                    cx.notify();
                });
            })
            .on_action(cx.listener(|s, _: &FindNext, _, cx| s.find_match(true, cx)))
            .on_action(cx.listener(|s, _: &FindPrevious, _, cx| s.find_match(false, cx)))
            .on_action(cx.listener(|s, _: &New, w, cx| s.new_tab(w, cx)))
            .on_action(cx.listener(|s, _: &Open, w, cx| s.pick(w, cx)))
            .on_action(cx.listener(|s, _: &Folder, w, cx| s.pick_folder(w, cx)))
            .on_action(
                cx.listener(|s, _: &Save, w, cx| s.save(s.layout.active, false, false, w, cx)),
            )
            .on_action(
                cx.listener(|s, _: &SaveAs, w, cx| s.save(s.layout.active, true, false, w, cx)),
            )
            .on_action(cx.listener(|s, _: &Close, w, cx| s.request_close(s.layout.active, w, cx)))
            .on_action(cx.listener(|s, _: &NextTab, w, cx| s.step(true, w, cx)))
            .on_action(cx.listener(|s, _: &PrevTab, w, cx| s.step(false, w, cx)))
            .on_action(cx.listener(|s, _: &Sidebar, _, cx| s.toggle_sidebar(cx)))
            .on_action(cx.listener(|s, _: &Wrap, w, cx| s.toggle_wrap(w, cx)))
            .on_action(cx.listener(|s, _: &Appearance, w, cx| s.cycle_theme(w, cx)))
            .on_action(cx.listener(|s, _: &SaveAll, w, cx| s.save_all(w, cx)))
            .on_action(cx.listener(|s, _: &Comment, w, cx| s.comment(w, cx)))
            .on_action(cx.listener(|s, _: &ZoomIn, _, cx| s.zoom(1, cx)))
            .on_action(cx.listener(|s, _: &ZoomOut, _, cx| s.zoom(-1, cx)))
            .on_action(cx.listener(|s, _: &ResetZoom, _, cx| s.zoom(0, cx)))
            .on_action(cx.listener(|s, _: &Quit, w, cx| {
                if s.flush(cx) {
                    w.remove_window()
                }
            }))
            .on_drop(
                cx.listener(|s, paths: &ExternalPaths, w, cx| {
                    s.open(paths.paths().to_vec(), w, cx)
                }),
            )
            .child(self.title_bar(w.viewport_size().width < px(865.), p, settings, cx))
            .child(
                h_flex()
                    .min_h_0()
                    .flex_1()
                    .w_full()
                    .when(!self.layout.collapsed, |el| el.child(self.sidebar(cx)))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .child(self.tabs(p, cx))
                            .when_some(self.regex.as_ref(), |el, panel| {
                                el.child(self.regex_bar(panel, cx))
                            })
                            .when_some(self.notice.clone(), |el, msg| {
                                el.child(
                                    h_flex()
                                        .bg(p.selected)
                                        .px_3()
                                        .py_1()
                                        .gap_2()
                                        .child(icon("circle-alert"))
                                        .child(div().flex_1().child(msg))
                                        .child(
                                            tool("dismiss", "x", self.tr("关闭提示", "Dismiss"))
                                                .on_click(cx.listener(|s, _, _, cx| {
                                                    s.notice = None;
                                                    cx.notify();
                                                })),
                                        ),
                                )
                            })
                            .child(div().min_h_0().flex_1().child(editor)),
                    ),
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
