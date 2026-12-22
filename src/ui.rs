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
mod title_menu;
pub(super) use title_menu::TitleMenu;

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
            paper: c(0xffffff, 0x18212e),
            ink: c(0x1e3043, 0xdce6f2),
            chrome: c(0xf5f8fb, 0x131c29),
            strip: c(0xeaf0f5, 0x101824),
            rule: c(0xdbe4ec, 0x2c3949),
            sub: c(0x52677d, 0xa1b3c9),
            hover: c(0xe2eaf1, 0x273548),
            selected: c(0xd7f1f6, 0x163c4b),
            accent: c(0x006e83, 0x53d8eb),
            folder: c(0x996015, 0xf7bd71),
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
    match file_icon(path) {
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
                .on_click(cx.listener(move |s, _, w, cx| s.find(replace, false, true, w, cx)))
        };

        // Keep GPUI's platform controls and the uninterrupted drag area between
        // the two groups. Only buttons opt out of the caption hit test.
        TitleBar::new()
            .on_close_window(cx.listener(|s, _, w, cx| {
                s.record_bounds(w);
                if s.flush(cx) {
                    w.remove_window()
                }
            }))
            .bg(p.strip)
            .h(px(40.))
            .border_b_0()
            .child(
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
                                !self.layout.collapsed,
                            )
                            .on_click(cx.listener(|s, _, _, cx| s.toggle_sidebar(cx))),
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
                    .when(width >= px(580.) && !active.placeholder(), |bar| {
                        bar.child(search(false))
                            .when(full, |bar| bar.child(search(true)))
                    })
                    .when(width >= px(650.), |bar| {
                        bar.child(
                            toggle(
                                action(
                                    "wrap",
                                    "text-wrap",
                                    self.tr("自动换行", "Word Wrap"),
                                    &Wrap,
                                ),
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
                        .when_some(tab.doc.path.clone(), |el, path| {
                            el.tooltip(move |w, cx| {
                                Tooltip::new(menus::display_path(&path)).build(w, cx)
                            })
                        })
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
                        .rounded_t(px(7.))
                        .when(active, |el| {
                            el.bg(background).font_weight(FontWeight::SEMIBOLD)
                        })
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
                        .child(
                            h_flex()
                                .w(px(16.))
                                .justify_center()
                                .when(tab.dirty, |el| {
                                    el.child(div().size(px(8.)).rounded_full().bg(p.accent))
                                })
                                .when(!tab.dirty, |el| {
                                    el.child(icon(file_icon(path)).text_color(file_color(path, p)))
                                }),
                        )
                        .child(div().max_w(px(186.)).truncate().child(name))
                        .child(
                            h_flex()
                                .id(("close", tab.id))
                                .role(Role::Button)
                                .aria_label(format!("{} {}", self.tr("关闭", "Close"), tab.name()))
                                .focusable()
                                .tab_stop(true)
                                .focus_visible(move |s| s.bg(p.rule))
                                .size(px(20.))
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
                                    .left(px(8.))
                                    .right(px(8.))
                                    .h(px(2.))
                                    .rounded_full()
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
            .pt(px(5.))
            .px(px(6.))
            .gap_1()
            .flex_shrink_0()
            .bg(p.strip)
            .text_size(px(13.))
            .child(strip)
            .child(
                action_tool("add", "plus", self.tr("新建", "New"), &New)
                    .on_click(cx.listener(|s, _, w, cx| s.new_tab(w, cx))),
            )
            .child(
                div()
                    .id("empty-tab-strip")
                    .flex_1()
                    .h_full()
                    .on_click(cx.listener(|s, ev: &ClickEvent, w, cx| {
                        if ev.click_count() == 2 {
                            s.new_tab(w, cx);
                        }
                    })),
            )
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

    fn show_start(&self, tab: &Tab, cx: &App) -> bool {
        self.store().is_some()
            && !self.loading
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
                .h(px(44.))
                .px_3()
                .cursor_pointer()
                .child(
                    h_flex()
                        .w_full()
                        .gap_3()
                        .child(icon(glyph).size(px(18.)).text_color(p.accent))
                        .child(label)
                        .child(div().flex_1())
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(p.sub)
                                .bg(p.chrome)
                                .rounded(px(5.))
                                .border_1()
                                .border_color(p.rule)
                                .px_2()
                                .py_0p5()
                                .child(keys),
                        ),
                )
        };
        v_flex()
            .id("start")
            .absolute()
            .inset_0()
            .items_center()
            .justify_center()
            .child(mark(64., w, cx))
            .child(
                div()
                    .mt_2()
                    .mb_1()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(28.))
                    .child("Runepad"),
            )
            .child(div().text_color(p.sub).child(self.tr(
                "直接输入，或将文件拖到这里",
                "Start typing or drop a file here",
            )))
            .child(
                v_flex()
                    .mt_5()
                    .w(px(280.))
                    .gap_1()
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
                    ),
            )
    }

    fn status(&self, width: Pixels, p: Palette, cx: &mut Cx) -> impl IntoElement {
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
        let words = t
            .words
            .map(|n| {
                format!(
                    "{n} {}",
                    self.tr("词", if n == 1 { "word" } else { "words" })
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
        let format_menu = !t.placeholder() && self.store().is_some();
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
        let compact = width < px(670.) || (big && width < px(900.));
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
            .when(!compact, |el| {
                el.child(div().mx_1().child(words)).child(separator(p))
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
                    .child(div().text_color(p.accent).child(language))
            })
    }
}

impl Render for Workspace {
    fn render(&mut self, w: &mut Window, cx: &mut Cx) -> impl IntoElement {
        let p = Palette::new(cx);
        let viewport = w.viewport_size();
        let explorer = self.explorer_width(viewport.width);
        let width = viewport.width - explorer;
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
        // Measure the whole row, not just the scroll viewport. Showing
        // another arrow during a manual scroll must not pull the tab back.
        if width < self.tab_area_width {
            self.tab_scroll.scroll_to_item(self.layout.active);
        }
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
            .when(self.store().is_some(), |el| el.child(self.tabs(p, cx)))
            .when_some(tab.search.as_ref().filter(|p| p.visible()), |el, panel| {
                el.child(self.search_bar(panel, width, cx))
            })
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
                    .child(editor)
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
                            && viewport.height >= px(460.)
                            && self.show_start(tab, cx),
                        |el| el.child(self.start(p, w, cx)),
                    ),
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
                .child(self.status(viewport.width, p, cx));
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
        .child(self.title_bar(w, p, cx))
        .child(
            h_flex()
                .items_stretch()
                .min_h_0()
                .flex_1()
                .w_full()
                .when(!self.layout.collapsed, |el| {
                    el.child(self.sidebar(explorer, cx))
                })
                .child(body),
        )
        .child(self.status(viewport.width, p, cx))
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
