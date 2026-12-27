use super::*;
use crate::menus::Panel;
use component::input::RopeExt;
use component::menu::{ContextMenuExt, DropdownMenu};
use component::{
    Icon, Selectable, Sizable,
    button::{Button, ButtonVariants},
    h_flex,
    tooltip::Tooltip,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder;
mod paths;
mod tabs;
mod title_menu;
pub(crate) use paths::path_hints;
pub(super) use tabs::CaptionCache;
pub(super) use title_menu::TitleMenu;

gpui_kit::actions!(
    runepad,
    [
        New,
        Open,
        Folder,
        AddFolder,
        RevealFile,
        Save,
        SaveAs,
        Close,
        NextTab,
        SwitchTab,
        RunTool,
        NewSameLanguage,
        ReviewConflict,
        FocusMode,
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
        CrossSearch,
        RecallResults,
        NextResult,
        PreviousResult,
        NextChange,
        PreviousChange,
        ReopenClosed,
        MarkLine,
        NextMark,
        PreviousMark,
        CloseFolder,
        FindNext,
        FindPrevious
    ]
);

pub(super) fn bind(cx: &mut App) {
    desk::register();
    navigator::bind(cx);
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
        primary!("p", &SwitchTab),
        primary!("shift-p", &RunTool),
        KeyBinding::new("f11", FocusMode, scope),
        primary!("o", &Open),
        primary!("shift-o", &Folder),
        primary!("shift-e", &RevealFile),
        primary!("shift-f", &CrossSearch),
        KeyBinding::new("f4", NextResult, scope),
        KeyBinding::new("shift-f4", PreviousResult, scope),
        KeyBinding::new("f7", NextChange, scope),
        KeyBinding::new("shift-f7", PreviousChange, scope),
        KeyBinding::new("f4", NextResult, Some("RunepadExplore")),
        KeyBinding::new("shift-f4", PreviousResult, Some("RunepadExplore")),
        KeyBinding::new("escape", component::input::Escape, Some("RunepadExplore")),
        primary!("shift-t", &ReopenClosed),
        primary!("f2", &MarkLine),
        KeyBinding::new("f2", NextMark, scope),
        KeyBinding::new("shift-f2", PreviousMark, scope),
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
        KeyBinding::new("escape", component::input::Escape, Some("ReadOnlyBrowser")),
        KeyBinding::new("ctrl-tab", NextTab, scope),
        KeyBinding::new("ctrl-shift-tab", PrevTab, scope),
        KeyBinding::new("alt-z", Wrap, scope),
    ]);
}

#[derive(Clone, Copy)]
pub(super) struct Palette {
    pub paper: Hsla,
    pub ink: Hsla,
    pub chrome: Hsla,
    pub strip: Hsla,
    pub rule: Hsla,
    pub sub: Hsla,
    pub hover: Hsla,
    pub selected: Hsla,
    pub accent: Hsla,
    pub folder: Hsla,
    pub code: Hsla,
    pub markup: Hsla,
}

impl Palette {
    pub fn new(cx: &App) -> Self {
        let dark = cx.theme().is_dark();
        let c = |light, night| Hsla::from(rgb(if dark { night } else { light }));
        Self {
            paper: c(0xffffff, 0x1b2028),
            ink: c(0x202e3c, 0xe0e6ef),
            chrome: c(0xf6f8fa, 0x161a21),
            strip: c(0xeef2f5, 0x12161c),
            rule: c(0xdce2e7, 0x303742),
            sub: c(0x536476, 0xa5b2c4),
            hover: c(0xe3e9ee, 0x292f3b),
            selected: c(0xd6efed, 0x153e43),
            accent: c(0x006f71, 0x62ded6),
            folder: c(0xa06312, 0xf0bc78),
            code: c(0x3369bc, 0x82baff),
            markup: c(0x7652ad, 0xbfa1ff),
        }
    }
}

// Rasterize the centered mark once per device size. Sampling the large
// launcher image at caption size loses the gap between the stem and leg.
fn mark(side: f32, w: &mut Window, cx: &mut App) -> Div {
    let pixels = DevicePixels((side * w.scale_factor()).round() as i32);
    let logo = w.use_keyed_state(("runepad-mark", pixels.0 as usize), cx, |_, cx| {
        let renderer = cx.svg_renderer();
        let svg = renderer.parse_svg(include_bytes!("ui/mark.svg")).ok()?;
        renderer
            .render_parsed(&svg, SvgSize::Size(size(pixels, pixels)))
            .ok()
    });
    div()
        .size(px(side))
        .flex_shrink_0()
        .when_some(logo.read(cx).clone(), |el, image| {
            el.child(img(image).size_full())
        })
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
        .accessibility_label(hint)
        .tooltip(hint)
}

fn action_tool(
    id: &'static str,
    glyph: &'static str,
    hint: &'static str,
    action: &dyn Action,
) -> Button {
    tool(id, glyph, hint)
        .size(px(28.))
        .tooltip_with_action(hint, action, Some("Runepad"))
}

pub(super) fn file_icon(path: &Path) -> &'static str {
    match language(Some(path)) {
        "text" => "file-text",
        "markdown" => "notebook-text",
        "css" => "palette",
        "html" => "code-xml",
        "python" => "file-code-corner",
        "json" | "toml" | "yaml" => "braces",
        _ => "file-code",
    }
}

pub(super) fn file_color(path: &Path, p: Palette) -> Hsla {
    glyph_color(file_icon(path), p)
}

fn glyph_color(glyph: &str, p: Palette) -> Hsla {
    match glyph {
        "braces" => p.folder,
        "file-code" | "file-code-corner" => p.code,
        "notebook-text" => p.accent,
        "palette" | "code-xml" => p.markup,
        _ => p.sub,
    }
}

fn separator(p: Palette) -> Div {
    div().h(px(16.)).w(px(1.)).flex_shrink_0().mx_1().bg(p.rule)
}

fn keycap(keys: &'static str, p: Palette) -> Div {
    div()
        .text_size(px(11.))
        .text_color(p.sub)
        .border_1()
        .border_color(p.rule)
        .rounded(px(4.))
        .px_1p5()
        .bg(p.chrome)
        .child(keys)
}

fn wide_picker(width: Pixels) -> bool {
    width
        >= px(if cfg!(target_os = "macos") {
            1140.
        } else {
            1040.
        })
}

impl Workspace {
    pub(super) fn tab_hints(&self) -> std::collections::HashMap<&Path, String> {
        path_hints(self.tabs.iter().filter_map(|tab| tab.doc.path.as_deref()))
    }

    pub(super) fn pane_widths(&self, viewport: Size<Pixels>) -> (Pixels, Pixels) {
        let preview = self.previewer.width(viewport);
        let tree = self.explorer_width(viewport.width);
        if self.focus_mode || tree == px(0.) {
            return (px(0.), preview);
        }
        if self.previewer.is_open() && viewport.width - preview < px(680.) {
            if self.previewer.prefer_tree {
                return (tree, px(0.));
            }
            return (px(0.), preview);
        }
        (tree, preview)
    }

    pub(super) fn show_sidebar(&mut self, cx: &mut Cx) {
        self.layout.collapsed = false;
        self.focus_mode = false;
        self.previewer.prefer_tree = true;
        cx.notify();
    }

    fn toggle_sidebar(&mut self, w: &Window, cx: &mut Cx) {
        if self.previewer.composing(cx) {
            return;
        }
        if self.pane_widths(w.viewport_size()).0 == px(0.) {
            self.show_sidebar(cx);
        } else {
            self.layout.collapsed = true;
            self.previewer.prefer_tree = false;
            cx.notify();
        }
        self.schedule(cx);
    }

    // This is a transient presentation state. Never persist hidden panels
    // or rewrite the user's wrapping and gutter preferences.
    pub(super) fn toggle_focus_mode(&mut self, w: &mut Window, cx: &mut Cx) {
        if self.native_dialog || self.composing(cx) {
            return;
        }
        self.title_menu = None;
        self.focus_mode = !self.focus_mode;
        if !self.focus_mode {
            self.reveal_tab(self.layout.active);
        }
        if !self.tabs[self.layout.active]
            .search
            .as_ref()
            .is_some_and(|p| p.has_focus(w, cx))
        {
            self.focus_before_open(w, cx);
        }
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

    fn title_bar(&self, w: &mut Window, p: Palette, cx: &mut Cx) -> impl IntoElement {
        let width = w.viewport_size().width;
        let tight = width < px(480.);
        let logo = mark(22., w, cx);
        let full = width >= px(840.);
        let labels = width >= px(960.);
        let active = &self.tabs[self.layout.active];
        let action = |id, glyph, hint, command: &dyn Action| {
            action_tool(id, glyph, hint, command)
                .with_size(component::Size::Medium)
                .size(px(30.))
                .rounded(px(6.))
                .text_color(p.ink)
                .occlude()
        };
        let toggle = |button: Button, enabled| {
            button
                .selected(enabled)
                .toggled(enabled)
                .when(enabled, |b| b.bg(p.selected).text_color(p.accent))
        };
        let menu = |id, label, panel| self.menu_trigger(id, label, panel, tight, p, cx);
        let divider = || separator(p).bg(p.sub.opacity(0.23));
        let (glyph, hint) = match self.layout.mode {
            Mode::System => (
                "contrast",
                self.tr(
                    "主题跟随系统 · 切换到浅色",
                    "System theme · Switch to Light",
                ),
            ),
            Mode::Light => (
                "sun",
                self.tr("浅色主题 · 切换到深色", "Light theme · Switch to Dark"),
            ),
            Mode::Dark => (
                "moon",
                self.tr("深色主题 · 跟随系统", "Dark theme · Use System"),
            ),
        };
        let search = |replace: bool| {
            let (id, glyph, label, command): (_, _, _, &dyn Action) = if replace {
                (
                    "replace",
                    "replace",
                    self.tr("替换", "Replace"),
                    &component::input::Replace,
                )
            } else {
                (
                    "find",
                    "search",
                    self.tr("查找", "Find"),
                    &component::input::Search,
                )
            };
            let selected = active
                .search
                .as_ref()
                .is_some_and(|s| s.showing_search(replace));
            toggle(action(id, glyph, label, command), selected)
                .when(labels, |b| {
                    b.w_auto()
                        .px_2()
                        .gap_1p5()
                        .child(div().text_size(px(13.)).child(label))
                })
                .on_click(cx.listener(move |s, _, w, cx| {
                    if !replace && s.previewer.browser_focused(w, cx) {
                        s.show_file_find(w, cx);
                    } else {
                        s.find(replace, false, true, w, cx);
                    }
                }))
        };

        // Keep GPUI's platform controls and the uninterrupted drag area between
        // the two groups. Only buttons opt out of the caption hit test.
        let frame = TitleBar::new()
            .on_close_window(cx.listener(|s, _, w, cx| {
                if s.request_exit(w, cx) {
                    w.remove_window()
                }
            }))
            .bg(if self.focus_mode { p.paper } else { p.chrome })
            .h(px(40.))
            .border_b_1()
            .border_color(p.rule);
        if self.focus_mode {
            let exit = self.tr("退出专注", "Exit Focus");
            let hint = active
                .doc
                .path
                .as_deref()
                .and_then(|path| self.tab_hints().remove(path));
            return frame.child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .pr_2()
                    .gap_2()
                    .child(logo)
                    .when(active.dirty, |el| {
                        el.child(div().size(px(7.)).rounded_full().bg(p.accent))
                    })
                    .child(
                        h_flex()
                            .id("focus-title")
                            .test_support()
                            .aria_label(active.display_location())
                            .when_some(active.doc.path.clone(), |el, path| {
                                el.tooltip(move |w, cx| {
                                    Tooltip::new(menus::display_path(&path)).build(w, cx)
                                })
                            })
                            .text_size(px(13.))
                            .text_color(p.sub)
                            .min_w_0()
                            .max_w(width * 0.35)
                            .child(div().min_w_0().truncate().child(active.name()))
                            .when_some(hint, |el, hint| {
                                el.gap_1p5()
                                    .child("·")
                                    .child(div().min_w_0().truncate().child(hint))
                            }),
                    )
                    .child(div().flex_1())
                    .when(width >= px(690.) && !active.placeholder(), |el| {
                        el.child(search(false))
                    })
                    .child(
                        action("leave-focus", "minimize", exit, &FocusMode)
                            .when(width >= px(570.), |b| {
                                b.w_auto()
                                    .px_2()
                                    .child(div().text_size(px(13.)).child(exit))
                            })
                            .on_click(cx.listener(|s, _, w, cx| s.toggle_focus_mode(w, cx))),
                    ),
            );
        }
        frame.child(
            h_flex()
                .flex_1()
                .gap(px(if tight { 2. } else { 3. }))
                .pr(px(if tight { 4. } else { 8. }))
                .min_w_0()
                .when(!w.is_window_active(), |bar| bar.opacity(0.78))
                .child(logo)
                .when(width >= px(720.), |bar| {
                    bar.child(
                        div()
                            .ml_1()
                            .mr_3()
                            .text_size(px(14.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Runepad"),
                    )
                })
                .child(menu("file", self.tr("文件", "File"), Panel::File))
                .child(menu("edit", self.tr("编辑", "Edit"), Panel::Edit))
                .child(menu("view", self.tr("视图", "View"), Panel::View))
                .child(menu("format", self.tr("格式", "Format"), Panel::Format))
                .when(width >= px(530.), |bar| {
                    bar.child(divider()).child(
                        toggle(
                            action(
                                "sidebar",
                                "panel-left",
                                self.tr("资源管理器", "Explorer"),
                                &Sidebar,
                            ),
                            self.pane_widths(w.viewport_size()).0 > px(0.),
                        )
                        .on_click(cx.listener(|s, _, w, cx| s.toggle_sidebar(w, cx))),
                    )
                })
                .when(full, |bar| {
                    bar.child(
                        action(
                            "open",
                            "folder-open",
                            self.tr("打开文件", "Open File"),
                            &Open,
                        )
                        .on_click(cx.listener(|s, _, w, cx| s.pick(w, cx))),
                    )
                    .child(
                        action("save", "save", self.tr("保存", "Save"), &Save)
                            .when(active.dirty, |b| b.text_color(p.accent))
                            .on_click(cx.listener(|s, _, w, cx| {
                                s.save(s.layout.active, false, false, w, cx)
                            })),
                    )
                })
                .child(div().flex_1())
                .when(wide_picker(width) && self.tabs.len() > 1, |bar| {
                    let label = self.tr("切换标签", "Switch Tab");
                    bar.child(
                        Button::new("tab-switcher")
                            .ghost()
                            .small()
                            .accessibility_label(label)
                            .tooltip_with_action(label, &SwitchTab, Some("Runepad"))
                            .occlude()
                            .cursor_pointer()
                            .h(px(28.))
                            .w(px(182.))
                            .px_2()
                            .bg(p.paper)
                            .border_1()
                            .border_color(p.rule)
                            .rounded(px(7.))
                            .text_color(p.sub)
                            .child(
                                h_flex()
                                    .w_full()
                                    .gap_2()
                                    .text_size(px(12.))
                                    .child(icon("panels-top-left").size(px(14.)))
                                    .child(label)
                                    .child(
                                        div().text_color(p.sub).child(self.tabs.len().to_string()),
                                    )
                                    .child(div().flex_1())
                                    .child(keycap(
                                        if cfg!(target_os = "macos") {
                                            "⌘ P"
                                        } else {
                                            "Ctrl P"
                                        },
                                        p,
                                    )),
                            )
                            .on_click(cx.listener(|s, _, w, cx| s.show_navigator(w, cx))),
                    )
                    .child(div().flex_1())
                })
                .when(width >= px(580.) && !active.placeholder(), |bar| {
                    bar.child(search(false))
                        .when(full, |bar| bar.child(search(true)))
                })
                .when(width >= px(650.), |bar| {
                    bar.child(
                        toggle(
                            action("wrap", "text-wrap", self.tr("自动换行", "Word Wrap"), &Wrap),
                            self.layout.wrap,
                        )
                        .on_click(cx.listener(|s, _, w, cx| s.toggle_wrap(w, cx))),
                    )
                    .child(divider())
                    .child(
                        action("mode", glyph, hint, &Appearance)
                            .on_click(cx.listener(|s, _, w, cx| s.cycle_theme(w, cx))),
                    )
                })
                .child(
                    action(
                        "settings",
                        "settings",
                        self.tr("设置", "Settings"),
                        &Preferences,
                    )
                    .on_click(cx.listener(|s, _, w, cx| s.settings_dialog(w, cx))),
                )
                .when(cfg!(windows) && !tight, |bar| bar.child(divider())),
        )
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
            if self.tabs[from].tools.pinned != self.tabs[to].tools.pinned {
                return;
            }
            let active = self.tabs[self.layout.active].id;
            let moved = self.tabs.remove(from);
            self.tabs.insert(to, moved);
            self.layout.active = self.tabs.iter().position(|t| t.id == active).unwrap_or(to);
            self.reveal_tab(to);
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

    fn show_start(&self, tab: &Tab, cx: &App) -> bool {
        !self.loading
            && self.tabs.len() == 1
            && self.layout.root.is_none()
            && self.notice.is_none()
            && tab.doc.path.is_none()
            && !tab.dirty
            && tab.revision == 0
            && !tab.search.as_ref().is_some_and(search::Panel::visible)
            && !tab.editor.read(cx).is_composing()
            && tab.editor.read(cx).text().len() == 0
    }

    // Open controls on the start page and in Explorer may disappear when
    // the request finishes. Return focus before starting it, not from an
    // async callback that could steal focus from a different document.
    pub(super) fn focus_before_open(&self, w: &mut Window, cx: &mut Cx) {
        if !self.composing(cx)
            && !self.explore.visible()
            && let Some(tab) = self.tabs.get(self.layout.active)
        {
            tab.editor.focus_handle(cx).focus(w, cx);
        }
    }

    // Keep the actual editor mounted and focused. The shortcuts never
    // become part of the document, its undo history or the checkpoint.
    fn start(&self, p: Palette, w: &mut Window, cx: &mut Cx) -> impl IntoElement {
        let mac = cfg!(target_os = "macos");
        let shortcut = |id: &'static str, glyph, label: &'static str, keys: &'static str| {
            Button::new(id)
                .ghost()
                .accessibility_label(format!("{label}  {keys}"))
                .w_full()
                .h(px(42.))
                .px_3()
                .cursor_pointer()
                .child(
                    h_flex()
                        .w_full()
                        .gap_3()
                        .child(icon(glyph).size(px(18.)).text_color(p.accent))
                        .child(label)
                        .child(div().flex_1())
                        .child(keycap(keys, p)),
                )
        };
        v_flex()
            .id("start")
            .absolute()
            .inset_0()
            .items_center()
            .justify_center()
            .child(
                h_flex()
                    .w(px(312.))
                    .px_3()
                    .gap_3()
                    .child(mark(48., w, cx))
                    .child(
                        v_flex()
                            .gap_0p5()
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_size(px(23.))
                                    .child("Runepad"),
                            )
                            .child(div().text_color(p.sub).text_size(px(13.)).child(self.tr(
                                "直接输入，或将文件拖到这里",
                                "Start typing or drop a file here",
                            ))),
                    ),
            )
            .child(
                v_flex()
                    .mt_4()
                    .pt_2()
                    .border_t_1()
                    .border_color(p.rule)
                    .w(px(312.))
                    .gap_0p5()
                    .child(
                        shortcut(
                            "start-file",
                            "file-text",
                            self.tr("打开文件", "Open File"),
                            if mac { "⌘ O" } else { "Ctrl + O" },
                        )
                        .on_click(cx.listener(|s, _, w, cx| {
                            s.focus_before_open(w, cx);
                            s.pick(w, cx)
                        })),
                    )
                    .child(
                        shortcut(
                            "start-folder",
                            "folder-open",
                            self.tr("打开文件夹", "Open Folder"),
                            if mac { "⇧ ⌘ O" } else { "Ctrl + Shift + O" },
                        )
                        .on_click(cx.listener(|s, _, w, cx| {
                            s.focus_before_open(w, cx);
                            s.pick_folder(w, cx)
                        })),
                    )
                    .child(
                        shortcut(
                            "start-focus",
                            "scan",
                            self.tr("专注书写", "Focus Mode"),
                            "F11",
                        )
                        .on_click(cx.listener(|s, _, w, cx| s.toggle_focus_mode(w, cx))),
                    ),
            )
    }

    fn status(&self, width: Pixels, p: Palette, cx: &mut Cx) -> impl IntoElement {
        #[cfg(all(test, feature = "ui-tests"))]
        self.tab_captions
            .status_renders
            .set(self.tab_captions.status_renders.get() + 1);
        let t = &self.tabs[self.layout.active];
        let state = t.editor.read(cx);
        // CodeMirror reports UTF-16 units. Use rope indices for both
        // endpoints so moving along a very long line never scans its prefix.
        let text = state.text();
        let cursor = state.cursor();
        let pos = text.offset_to_point(cursor);
        let column = text.offset_to_offset_utf16(cursor)
            - text.offset_to_offset_utf16(text.line_start_offset(pos.row));
        let big = t.doc.large_on_disk || state.text().len() >= LARGE;
        let selection = state.selected_range();
        let selected = !selection.is_empty();
        let words = t
            .words
            .map(|n| {
                format!(
                    "{n} {}",
                    self.tr("字", if n == 1 { "word" } else { "words" })
                )
            })
            .unwrap_or("…".into());
        let (glyph, label) = if t.awaiting_restore() {
            ("loader-circle", self.tr("正在加载", "Loading"))
        } else if t.placeholder() {
            (
                "circle-alert",
                self.tr("未加载 · 只读", "Unavailable · Read only"),
            )
        } else if t.saving {
            ("loader-circle", self.tr("正在保存", "Saving"))
        } else if t.dirty {
            ("pen-line", self.tr("未保存", "Modified"))
        } else if t.doc.path.is_some() {
            ("circle-check", self.tr("已保存", "Saved"))
        } else {
            ("file", self.tr("新文档", "New document"))
        };
        let language = match state.language_name().as_ref() {
            "text" => self.tr("纯文本", "Plain text").to_owned(),
            "markdown" => "Markdown".into(),
            "typescript" => "TypeScript".into(),
            "javascript" => "JavaScript".into(),
            "rust" => "Rust".into(),
            "python" => "Python".into(),
            other => other.to_uppercase(),
        };
        let position = format!(
            "{} {}, {} {}",
            self.tr("行", "Ln"),
            pos.row + 1,
            self.tr("列", "Col"),
            column + 1
        );
        let format_menu = !t.placeholder();
        let button = |id: &'static str, text: String, hint: &'static str| {
            Button::new(id)
                .ghost()
                .compact()
                .xsmall()
                .h(px(24.))
                .px_1p5()
                .accessibility_label(format!("{hint} · {text}"))
                .label(text)
                .tooltip(hint)
                .text_color(p.sub)
        };
        let compact = width < px(670.) || (big && width < px(900.)) || t.doc.over_open_limit;
        let stats = if selected {
            let n = text.byte_to_char_idx(selection.end) - text.byte_to_char_idx(selection.start);
            if self.layout.locale == "en-US" {
                format!("{n} selected")
            } else {
                format!("已选 {n} 字符")
            }
        } else if width >= px(840.) && !big {
            format!(
                "{words}  ·  {} {}",
                text.len_chars(),
                self.tr("字符", "chars")
            )
        } else {
            words
        };
        h_flex()
            .id(("editor-status", t.id))
            .overflow_x_scroll()
            .flex_shrink_0()
            .h(px(30.))
            .border_t_1()
            .border_color(p.rule)
            .bg(p.chrome)
            .px_3()
            .gap_1()
            .text_size(px(12.))
            .text_color(p.sub)
            .whitespace_nowrap()
            .child(
                h_flex()
                    .gap_1()
                    .child(icon(glyph).size(px(14.)).text_color(if t.placeholder() {
                        p.folder
                    } else {
                        p.accent
                    }))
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
            .when(!t.placeholder(), |el| {
                el.child(
                    button(
                        "status-position",
                        position,
                        self.tr("跳转到行", "Go to Line"),
                    )
                    .tooltip_with_action(
                        self.tr("跳转到行", "Go to Line"),
                        &search::GoToLine,
                        Some("Runepad"),
                    )
                    .on_click(cx.listener(|s, _, w, cx| s.go_to_line(w, cx))),
                )
            })
            .when(format_menu && (!compact || (selected && width >= px(530.) && !big)), |el| {
                let hint = if selected {
                    self.tr("当前主选区的字符数，包含空白和换行", "Characters in the primary selection, including whitespace")
                } else {
                    self.tr("中日韩文字逐字计数，其他字母和数字按词计。字符数包含空白和换行。",
                        "CJK letters count individually. Other letters and digits count in words. Characters include whitespace.")
                };
                el.child(div().id("document-count").test_support().mx_1()
                    .aria_label(stats.clone())
                    .tooltip(move |w,cx| Tooltip::new(hint).build(w,cx))
                    .when(selected, |s| s.text_color(p.accent)).child(stats)).child(separator(p))
            })
            .when(format_menu, |el| {
                el.child(
                    button(
                        "status-encoding",
                        t.doc.encoding.clone(),
                        self.tr("格式与编码", "Format and Encoding"),
                    )
                    .dropdown_menu_with_anchor(Anchor::BottomRight, self.menu(Panel::Format, cx)),
                )
                .child(
                    button(
                        "status-eol",
                        t.doc.eol.clone(),
                        self.tr("换行符", "Line Endings"),
                    )
                    .dropdown_menu_with_anchor(Anchor::BottomRight, self.menu(Panel::Endings, cx)),
                )
            })
            .when(!format_menu, |el| {
                el.child(t.doc.encoding.clone()).child(t.doc.eol.clone())
            })
            .when(self.layout.wrap && !compact, |el| {
                el.child(icon("text-wrap").text_color(p.accent))
            })
            .when(!compact, |el| {
                el.child(separator(p))
                    .child(button("status-language",language,self.tr("切换语言模式","Change language mode")).text_color(p.accent)
                          .dropdown_menu_with_anchor(Anchor::BottomRight,self.menu(Panel::Language,cx)))
            })
    }
}

impl Render for Workspace {
    fn render(&mut self, w: &mut Window, cx: &mut Cx) -> impl IntoElement {
        let p = Palette::new(cx);
        let viewport = w.viewport_size();
        self.preview_edited(cx);
        self.refresh_changes(cx);
        // A resize can force the two panes to share one slot. Keep the
        // composing input mounted, including the frame after it commits.
        if self.previewer.prefer_tree && self.previewer.composing(cx) {
            self.previewer.prefer_tree = false;
        }
        let (explorer, preview_width) = self.pane_widths(viewport);
        let width = (viewport.width - explorer - preview_width).max(px(1.));
        let root = v_flex()
            .id("runepad")
            .size_full()
            .overflow_hidden()
            .bg(cx.theme().background)
            .font(ui_font(cx.theme().font_family.clone()))
            .text_color(cx.theme().foreground)
            .text_size(px(14.));
        let Some(tab) = self.tabs.get(self.layout.active) else {
            return root.items_center().justify_center().child("Runepad");
        };
        // A wheel event can leave keyboard focus unchanged. Reveal the
        // focused header or close button just once per focus transition.
        let keyboard_focus = if !self.focus_mode
            && w.last_input_was_keyboard()
            && !tab.editor.focus_handle(cx).is_focused(w)
        {
            w.focused(cx).map(|h| h.downgrade())
        } else {
            None
        };
        let resized = width != self.tab_area_width;
        if keyboard_focus.is_some()
            && (resized || self.tab_keyboard_focus != keyboard_focus)
            && let Some(i) = self
                .tabs
                .iter()
                .position(|t| t.header_focus.contains_focused(w, cx))
        {
            self.reveal_tab(i);
        } else if resized {
            // Widening the strip can also widen earlier truncated tabs.
            self.reveal_tab(self.layout.active);
        }
        self.tab_keyboard_focus = keyboard_focus;
        self.tab_area_width = width;
        let markdown = tab.editor.read(cx).language_name().as_ref() == "markdown";
        let editor = component::input::Editor::new(&tab.editor)
            .readonly(tab.placeholder())
            .bordered(false)
            .appearance(false)
            .font(ui_font(self.editor_font.clone()))
            .text_size(px(self.layout.font_size as f32))
            .px_2()
            .when(!self.layout.wrap, |editor| {
                editor.px_3().gutter_style(
                    component::input::GutterStyle::default()
                        .with_gap(px(14.))
                        .with_line_number_font_size(
                            px((self.layout.font_size as f32 - 1.).max(9.)),
                        ),
                )
            })
            .py_2()
            .when(markdown, |editor| {
                editor
                    .line_height(relative(1.65))
                    .pt(px(14.))
                    .pb(px(18.))
                    .pl(px(18.))
                    .pr(px(22.))
            })
            .h(relative(1.))
            .aria_label(self.tr("编辑区", "Editor"));
        let body = v_flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .when(!self.focus_mode, |el| el.child(self.tabs(w, cx)))
            .when_some(tab.search.as_ref().filter(|p| p.visible()), |el, panel| {
                el.child(self.search_bar(panel, width, cx))
            })
            .children(self.conflict_banner(width, p, cx))
            .children(self.change_details(cx))
            .when_some(
                self.checkpoint_error
                    .clone()
                    .or_else(|| self.notice.clone()),
                |el, msg| {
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
                                    .child(msg)
                                    .when(self.checkpoint_error.is_some(), |el| {
                                        el.children(self.notice.clone())
                                    }),
                            )
                            .when(self.notice.is_some(), |el| {
                                el.child(
                                    tool("dismiss", "x", self.tr("关闭提示", "Dismiss")).on_click(
                                        cx.listener(|s, _, _, cx| {
                                            s.notice = None;
                                            cx.notify();
                                        }),
                                    ),
                                )
                            }),
                    )
                },
            )
            .child(
                div()
                    .key_context("RunepadBody")
                    .relative()
                    .min_h_0()
                    .flex_1()
                    .when(self.focus_mode && (markdown || self.layout.wrap), |el| {
                        el.mx(((width - px(880.)) * 0.5).max(px(0.)))
                    })
                    .child(editor)
                    .children(self.change_rail(cx))
                    .when(self.layout.whitespace, |el| {
                        el.child(desk::line_ends(tab.editor.clone(), p.sub))
                    })
                    .when(tab.placeholder() && !tab.awaiting_restore(), |el| {
                        let id = tab.id;
                        el.child(
                            div()
                                .absolute()
                                .inset_0()
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(
                                    Button::new("retry-file")
                                        .icon(icon("refresh-cw"))
                                        .label(self.tr("重新读取", "Retry"))
                                        .on_click(cx.listener(move |s, _, w, cx| {
                                            if s.tabs.get(s.layout.active).is_some_and(|t| {
                                                t.id == id
                                                    && t.placeholder()
                                                    && !t.awaiting_restore()
                                            }) {
                                                s.reload(None, w, cx);
                                            }
                                        })),
                                ),
                        )
                    })
                    .when(
                        width >= px(360.)
                            && !self.focus_mode
                            && viewport.height >= px(460.)
                            && self.show_start(tab, cx),
                        |el| el.child(self.start(p, w, cx)),
                    ),
            );
        // Kit blocks native input in read-only mode. Workspace commands can
        // also edit programmatically (line operations, comments and replace).
        let browser_focus = preview_width > px(0.) && self.previewer.browser_focused(w, cx);
        let root = root
            .key_context(if self.explore.visible() {
                "RunepadExplore"
            } else if self.navigator.is_some() {
                "RunepadNavigator"
            } else {
                "Runepad"
            })
            .when(browser_focus, |root| search::guard_preedit(root, cx))
            .when(self.navigator.is_none(), |root| {
                root.on_action(cx.listener(|s, _: &NextResult, w, cx| {
                    s.step_explore_match(true, w, cx);
                }))
                .on_action(cx.listener(|s, _: &PreviousResult, w, cx| {
                    s.step_explore_match(false, w, cx);
                }))
            })
            .when(
                !tab.placeholder()
                    && self.navigator.is_none()
                    && !self.explore.visible()
                    && !browser_focus,
                |root| {
                    self.search_keys(root, cx)
                        .on_action(cx.listener(|s, _: &Comment, w, cx| s.comment(w, cx)))
                },
            )
            .on_action(cx.listener(|s, _: &Quit, w, cx| {
                if s.request_exit(w, cx) {
                    w.remove_window()
                }
            }));
        let root = root.when(
            self.navigator.is_none() && !self.explore.visible(),
            |root| {
                let root = root
                    .on_action(cx.listener(|s, _: &CrossSearch, w, cx| {
                        s.show_explore(explore::Scope::Folders, w, cx)
                    }))
                    .on_action(cx.listener(|s, _: &RecallResults, w, cx| s.recall_explore(w, cx)))
                    .on_action(cx.listener(|s, _: &NextChange, w, cx| s.step_change(true, w, cx)))
                    .on_action(
                        cx.listener(|s, _: &PreviousChange, w, cx| s.step_change(false, w, cx)),
                    )
                    .on_action(cx.listener(|s, _: &ReopenClosed, w, cx| s.reopen_closed(w, cx)))
                    .on_action(cx.listener(|s, _: &MarkLine, _, cx| s.toggle_bookmark(cx)))
                    .on_action(cx.listener(|s, _: &NextMark, w, cx| s.go_bookmark(true, w, cx)))
                    .on_action(
                        cx.listener(|s, _: &PreviousMark, w, cx| s.go_bookmark(false, w, cx)),
                    )
                    .on_action(cx.listener(|s, _: &SwitchTab, w, cx| s.show_navigator(w, cx)))
                    .on_action(cx.listener(|s, _: &RunTool, w, cx| s.show_tools(w, cx)))
                    .on_action(
                        cx.listener(|s, _: &NewSameLanguage, w, cx| s.new_same_language(w, cx)),
                    )
                    .on_action(cx.listener(|s, _: &ReviewConflict, _, cx| s.review_conflict(cx)))
                    .on_action(cx.listener(|s, _: &FocusMode, w, cx| s.toggle_focus_mode(w, cx)))
                    .on_action(cx.listener(|s, _: &Preferences, w, cx| s.settings_dialog(w, cx)))
                    .on_action(cx.listener(|s, _: &Wrap, w, cx| s.toggle_wrap(w, cx)))
                    .on_action(cx.listener(|s, _: &Appearance, w, cx| s.cycle_theme(w, cx)))
                    .on_action(cx.listener(|s, _: &ZoomIn, _, cx| s.zoom(1, cx)))
                    .on_action(cx.listener(|s, _: &ZoomOut, _, cx| s.zoom(-1, cx)))
                    .on_action(cx.listener(|s, _: &ResetZoom, _, cx| s.zoom(0, cx)));
                root.on_action(
                    cx.listener(|s, a: &menus::OpenRecent, w, cx| {
                        s.open_recent(a.0.clone(), w, cx)
                    }),
                )
                .on_action(cx.listener(|s, _: &ClearRecent, _, cx| s.clear_recent(cx)))
                .on_action(cx.listener(|s, _: &CloseFolder, _, cx| s.close_folder(cx)))
                .on_action(cx.listener(|s, _: &New, w, cx| s.new_tab(w, cx)))
                .on_action(cx.listener(|s, _: &Open, w, cx| s.pick(w, cx)))
                .on_action(cx.listener(|s, _: &Folder, w, cx| s.pick_folder(w, cx)))
                .on_action(cx.listener(|s, _: &AddFolder, w, cx| s.add_folder(w, cx)))
                .on_action(cx.listener(|s, _: &RevealFile, _, cx| s.reveal_active(cx)))
                .on_action(
                    cx.listener(|s, _: &Save, w, cx| s.save(s.layout.active, false, false, w, cx)),
                )
                .on_action(
                    cx.listener(|s, _: &SaveAs, w, cx| s.save(s.layout.active, true, false, w, cx)),
                )
                .on_action(
                    cx.listener(|s, _: &Close, w, cx| s.request_close(s.layout.active, w, cx)),
                )
                .on_action(cx.listener(|s, _: &NextTab, w, cx| s.step(true, w, cx)))
                .on_action(cx.listener(|s, _: &PrevTab, w, cx| s.step(false, w, cx)))
                .on_action(cx.listener(|s, _: &Sidebar, w, cx| s.toggle_sidebar(w, cx)))
                .on_action(cx.listener(|s, _: &SaveAll, w, cx| s.save_all(w, cx)))
                .on_drop(cx.listener(|s, paths: &ExternalPaths, w, cx| {
                    s.drop_paths(paths.paths().to_vec(), w, cx)
                }))
            },
        );
        root.child(self.title_bar(w, p, cx))
            .child(
                h_flex()
                    .items_stretch()
                    .min_h_0()
                    .flex_1()
                    .w_full()
                    .when(explorer > px(0.), |el| el.child(self.sidebar(explorer, cx)))
                    .child(body)
                    .when(preview_width > px(0.), |el| {
                        el.child(self.render_preview(viewport, p, cx))
                    }),
            )
            .when(
                !self.focus_mode || tab.placeholder() || tab.doc.over_open_limit || tab.saving,
                |el| el.child(self.status(viewport.width, p, cx)),
            )
            .when(self.explore.visible(), |el| {
                el.child(self.render_explore(viewport, p, cx))
            })
            .when(self.navigator.is_some(), |el| {
                el.child(self.render_navigator(viewport, p, cx))
            })
    }
}

#[derive(Clone)]
struct DraggedTab(usize, SharedString);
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
