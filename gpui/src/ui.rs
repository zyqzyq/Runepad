use super::*;
use component::{
    Icon, Sizable,
    button::{Button, ButtonVariants},
    h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder;

gpui_kit::actions!(
    runepad,
    [
        New, Open, Folder, Save, SaveAs, Close, NextTab, PrevTab, Sidebar, Wrap, Appearance
    ]
);

pub(super) fn bind(cx: &mut App) {
    let scope = Some("Runepad");
    cx.bind_keys([
        KeyBinding::new("ctrl-n", New, scope),
        KeyBinding::new("ctrl-o", Open, scope),
        KeyBinding::new("ctrl-shift-o", Folder, scope),
        KeyBinding::new("ctrl-s", Save, scope),
        KeyBinding::new("ctrl-shift-s", SaveAs, scope),
        KeyBinding::new("ctrl-w", Close, scope),
        KeyBinding::new("ctrl-tab", NextTab, scope),
        KeyBinding::new("ctrl-shift-tab", PrevTab, scope),
        KeyBinding::new("ctrl-b", Sidebar, scope),
        KeyBinding::new("alt-z", Wrap, scope),
        KeyBinding::new("ctrl-shift-l", Appearance, scope),
        KeyBinding::new("ctrl-r", component::input::Replace, scope),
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

    fn title_bar(&self, p: Palette, cx: &mut Cx) -> impl IntoElement {
        let (glyph, hint) = match self.layout.mode {
            Mode::System => ("monitor", "跟随系统 · 切换主题  Ctrl+Shift+L"),
            Mode::Light => ("sun", "浅色 · 切换主题  Ctrl+Shift+L"),
            Mode::Dark => ("moon", "深色 · 切换主题  Ctrl+Shift+L"),
        };
        let separator = || div().h(px(16.)).w(px(1.)).mx_1().bg(p.rule);
        TitleBar::new()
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
                    .child(
                        tool("sidebar", "panel-left", "资源管理器  Ctrl+B")
                            .on_click(cx.listener(|s, _, _, cx| s.toggle_sidebar(cx))),
                    )
                    .child(separator())
                    .child(
                        tool("new", "file-plus", "新建  Ctrl+N")
                            .on_click(cx.listener(|s, _, w, cx| s.new_tab(w, cx))),
                    )
                    .child(
                        tool("open", "file-text", "打开文件  Ctrl+O")
                            .on_click(cx.listener(|s, _, w, cx| s.pick(w, cx))),
                    )
                    .child(
                        tool("dir", "folder-open", "打开文件夹  Ctrl+Shift+O")
                            .on_click(cx.listener(|s, _, w, cx| s.pick_folder(w, cx))),
                    )
                    .child(tool("save", "save", "保存  Ctrl+S").on_click(
                        cx.listener(|s, _, w, cx| s.save(s.layout.active, false, false, w, cx)),
                    ))
                    .child(
                        tool("save-as", "save-pen", "另存为  Ctrl+Shift+S").on_click(
                            cx.listener(|s, _, w, cx| s.save(s.layout.active, true, false, w, cx)),
                        ),
                    )
                    .child(separator())
                    .child(
                        tool("find", "search", "查找  Ctrl+F")
                            .on_click(cx.listener(|s, _, _, cx| s.find(false, cx))),
                    )
                    .child(
                        tool("replace", "replace", "替换  Ctrl+H / Ctrl+R")
                            .on_click(cx.listener(|s, _, _, cx| s.find(true, cx))),
                    )
                    .child(div().flex_1())
                    .child(
                        tool("wrap", "text-wrap", "自动换行  Alt+Z")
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
                    .child(icon(file_icon(path)).text_color(file_color(path, p)))
                    .child(div().max_w(px(186.)).truncate().child(tab.name()))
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
                tool("add", "plus", "新建  Ctrl+N")
                    .on_click(cx.listener(|s, _, w, cx| s.new_tab(w, cx))),
            )
            .child(div().flex_1())
            .when(self.tabs.len() > 3, |el| {
                el.child(
                    tool("previous", "chevron-left", "上一标签  Ctrl+Shift+Tab")
                        .on_click(cx.listener(|s, _, w, cx| s.step(false, w, cx))),
                )
                .child(
                    tool("next", "chevron-right", "下一标签  Ctrl+Tab")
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
        let words = t.words.map(|n| format!("{n} 词")).unwrap_or("…".into());
        let label = if t.saving {
            "正在保存"
        } else if t.dirty {
            "未保存"
        } else if t.doc.path.is_some() {
            "已保存"
        } else {
            "新文档"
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
                el.child(div().text_color(p.folder).child("大文件 · 纯文本"))
            })
            .child(div().flex_1())
            .child(format!(
                "第 {} 行，第 {} 列",
                pos.line + 1,
                pos.character + 1
            ))
            .child(words)
            .child(t.doc.encoding.clone())
            .child(t.doc.eol.clone())
            .when(self.layout.wrap, |el| el.child("自动换行"))
            .child(
                div()
                    .text_color(p.accent)
                    .child(state.language_name().to_uppercase()),
            )
    }
}

impl Render for Workspace {
    fn render(&mut self, _: &mut Window, cx: &mut Cx) -> impl IntoElement {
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
            .font_family("Consolas")
            .text_size(px(15.))
            .px_2()
            .py_2()
            .h(relative(1.))
            .aria_label("编辑区");
        root.key_context("Runepad")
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
            .on_drop(
                cx.listener(|s, paths: &ExternalPaths, w, cx| {
                    s.open(paths.paths().to_vec(), w, cx)
                }),
            )
            .child(self.title_bar(p, cx))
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
                            .when_some(self.notice.clone(), |el, msg| {
                                el.child(
                                    h_flex()
                                        .bg(p.selected)
                                        .px_3()
                                        .py_1()
                                        .gap_2()
                                        .child(icon("circle-alert"))
                                        .child(div().flex_1().child(msg))
                                        .child(tool("dismiss", "x", "关闭提示").on_click(
                                            cx.listener(|s, _, _, cx| {
                                                s.notice = None;
                                                cx.notify();
                                            }),
                                        )),
                                )
                            })
                            .child(div().min_h_0().flex_1().child(editor)),
                    ),
            )
            .child(self.status(p, cx))
    }
}
