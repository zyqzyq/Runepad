use super::*;
use component::input::TabSize;
use session::WindowState;

// GPUI's Windows backend exposes logical bounds but no scale on PlatformDisplay.
// Its display ID is the HMONITOR (gpui_platform_windows 0.3.0, display.rs).
#[cfg(windows)]
#[allow(unsafe_code)]
fn legacy_scale(id: DisplayId) -> f32 {
    use windows::Win32::{
        Graphics::Gdi::HMONITOR,
        UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
    };
    let monitor = HMONITOR(u64::from(id) as _);
    let (mut x, mut y) = (0, 0);
    // SAFETY: the handle comes from a live GPUI display, never from session
    // input. The two output pointers are distinct and valid for this call.
    if unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut x, &mut y) }.is_ok() && x > 0 {
        x as f32 / 96.
    } else {
        1.
    }
}

#[cfg(target_os = "macos")]
fn legacy_screen(display: &dyn PlatformDisplay) -> (f32, Point<Pixels>) {
    // MacDisplay's ID is CGDirectDisplayID. Tauri used global physical
    // coordinates, while GPUI accepts logical ones relative to NSScreen.
    let cg = core_graphics::display::CGDisplay::new(u64::from(display.id()) as u32);
    let origin = cg.bounds().origin;
    let scale = cg
        .display_mode()
        .filter(|m| m.width() > 0)
        .map_or(1., |m| m.pixel_width() as f32 / m.width() as f32);
    (scale, point(px(origin.x as f32), px(origin.y as f32)))
}

#[cfg(not(target_os = "macos"))]
fn legacy_screen(display: &dyn PlatformDisplay) -> (f32, Point<Pixels>) {
    #[cfg(windows)]
    let scale = legacy_scale(display.id());
    // GPUI uses X11 (including XWayland). Its display ID is the X screen
    // index and its width is the root width divided by the effective scale.
    #[cfg(target_os = "linux")]
    let scale = {
        use x11rb::connection::Connection;
        x11rb::connect(None)
            .ok()
            .and_then(|(c, _)| {
                let root = c.setup().roots.get(u64::from(display.id()) as usize)?;
                Some(f32::from(root.width_in_pixels) / f32::from(display.bounds().size.width))
            })
            .unwrap_or(1.)
    };
    #[cfg(not(any(windows, target_os = "linux")))]
    let scale = 1.;
    (scale, Point::default())
}

fn fit(
    saved: WindowState,
    screen: Bounds<Pixels>,
    scale: f32,
    offset: Point<Pixels>,
) -> Option<Bounds<Pixels>> {
    let scale = if scale.is_finite() && scale > 0. {
        scale
    } else {
        1.
    };
    let origin = point(px(saved.x as f32 / scale), px(saved.y as f32 / scale)) - offset;
    let size = size(
        px(saved.width as f32 / scale)
            .max(px(400.))
            .min(screen.size.width),
        px(saved.height as f32 / scale)
            .max(px(300.))
            .min(screen.size.height),
    );
    // A maximized WebView window can start slightly above/left of the
    // display. Test its center as well, then keep the whole title bar visible.
    if !screen.contains(&Bounds::new(origin, size).center()) && !screen.contains(&origin) {
        return None;
    }
    Some(Bounds::new(
        point(
            origin
                .x
                .max(screen.origin.x)
                .min(screen.right() - size.width),
            origin
                .y
                .max(screen.origin.y)
                .min(screen.bottom() - size.height),
        ),
        size,
    ))
}

pub(super) fn window_bounds(
    layout: &Layout,
    fallback: Size<Pixels>,
    cx: &App,
) -> (WindowBounds, Option<DisplayId>) {
    let centered = || WindowBounds::centered(None, fallback, cx);
    let Some(saved) = layout.window.filter(|_| !cfg!(feature = "bench")) else {
        return (centered(), None);
    };
    let restored = |bounds| {
        if saved.maximized {
            WindowBounds::Maximized(bounds)
        } else {
            WindowBounds::Windowed(bounds)
        }
    };
    // A Wayland output ID is not an X11 screen number. GPUI doesn't
    // expose that output's scale before opening a window.
    #[cfg(target_os = "linux")]
    let convert = saved.physical && cx.compositor_name() == "X11";
    #[cfg(not(target_os = "linux"))]
    let convert = saved.physical;
    for display in cx.displays() {
        let (scale, offset) = if convert {
            legacy_screen(display.as_ref())
        } else {
            (1., Point::default())
        };
        if let Some(bounds) = fit(saved, display.visible_bounds(), scale, offset) {
            return (restored(bounds), Some(display.id()));
        }
    }
    (restored(centered().get_bounds()), None)
}

impl Workspace {
    // Resolve the old CSS list once, without replacing a saved preference
    // when one of its fonts is temporarily unavailable on this machine.
    pub(super) fn resolve_font(layout: &Layout, cx: &App) -> SharedString {
        if layout.font_fallbacks.is_empty() || cfg!(test) {
            return layout.font_family.clone().into();
        }
        let installed = cx.text_system().all_font_names();
        std::iter::once(&layout.font_family)
            .chain(&layout.font_fallbacks)
            .find(|name| installed.iter().any(|f| f.eq_ignore_ascii_case(name)))
            .cloned()
            .unwrap_or_else(|| "monospace".to_string())
            .into()
    }

    pub(super) fn record_bounds(&mut self, w: &Window) {
        let state = w.window_bounds();
        let bounds = state.get_bounds();
        if bounds.size.width < px(300.)
            || bounds.size.height < px(200.)
            || bounds.origin.x < px(-30000.)
        {
            return;
        }
        self.layout.window = Some(WindowState {
            x: f32::from(bounds.origin.x) as i32,
            y: f32::from(bounds.origin.y) as i32,
            width: f32::from(bounds.size.width) as u32,
            height: f32::from(bounds.size.height) as u32,
            maximized: matches!(state, WindowBounds::Maximized(_)),
            physical: false,
        });
    }

    pub(super) fn tr(&self, zh: &'static str, en: &'static str) -> &'static str {
        if self.layout.locale == "en-US" {
            en
        } else {
            zh
        }
    }

    pub(super) fn remember(&mut self, p: &Path, cx: &App) {
        let key = session::recent_key(p);
        self.layout.recent.retain(|v| session::recent_key(v) != key);
        self.layout.recent.insert(0, p.to_owned());
        self.layout.recent.truncate(session::RECENT_LIMIT);
        menus::native(&self.layout, cx);
    }

    pub(super) fn clear_recent(&mut self, cx: &mut Cx) {
        self.layout.skip_legacy_recent = true;
        self.layout.recent.clear();
        menus::native(&self.layout, cx);
        self.schedule(cx);
        cx.notify();
    }

    pub(super) fn tab_size(&self) -> TabSize {
        TabSize {
            tab_size: self.layout.tab_size.unwrap_or(4),
            hard_tabs: false,
        }
    }

    pub(super) fn settings_changed(&mut self, w: &mut Window, cx: &mut Cx) {
        self.editor_font = Self::resolve_font(&self.layout, cx);
        component::set_locale(&self.layout.locale);
        if self.store().is_some() {
            menus::native(&self.layout, cx);
        }
        self.apply_theme(w, cx);
        self.sync_title(w);
        let tab_size = self.tab_size();
        for tab in &self.tabs {
            tab.editor.update(cx, |s, cx| {
                s.set_line_number(self.layout.line_numbers.unwrap_or(true), w, cx);
                s.set_tab_size(tab_size, cx);
            });
        }
        self.schedule(cx);
        cx.notify();
    }

    pub(super) fn zoom(&mut self, amount: i32, cx: &mut Cx) {
        self.layout.font_size = if amount == 0 {
            14
        } else {
            self.layout
                .font_size
                .saturating_add_signed(amount)
                .clamp(9, 48)
        };
        self.schedule(cx);
        cx.notify();
    }

    // Theme::change reloads the Kit theme even when the mode hasn't changed.
    // Apply shell, inputs and editor surfaces after each reload.
    pub(super) fn color_syntax(&self, cx: &mut App) {
        let p = ui::Palette::new(cx);
        let dark = cx.theme().is_dark();
        let c = |light, night| Hsla::from(rgb(if dark { night } else { light }));
        let colors = match (self.layout.syntax_theme.as_str(), dark) {
            ("dracula", true) => ["#ff79c6", "#f1fa8c", "#50fa7b", "#bd93f9", "#8290be"],
            ("dracula", false) => ["#a11976", "#855900", "#067644", "#7741b1", "#62729e"],
            ("nord", true) => ["#81a1c1", "#a3be8c", "#88c0d0", "#b48ead", "#8694ae"],
            ("nord", false) => ["#465e88", "#486a35", "#176278", "#90497c", "#68758c"],
            ("tokyo-night", true) => ["#bb9af7", "#9ece6a", "#7aa2f7", "#ff9e64", "#858eb3"],
            ("tokyo-night", false) => ["#7241a3", "#486e22", "#315caa", "#9e4d20", "#65739a"],
            ("github-light", false) => ["#cf222e", "#0a3069", "#8250df", "#0550ae", "#57606a"],
            ("github-light", true) => ["#ff7b72", "#a5d6ff", "#d2a8ff", "#79c0ff", "#8b949e"],
            ("xcode-light", false) => ["#ad3da4", "#c41a16", "#326d74", "#1c00cf", "#5d6c79"],
            ("xcode-light", true) => ["#fc5fa3", "#fc6a5d", "#67b7a4", "#d0bf69", "#87959c"],
            ("vscode-dark", true) => ["#569cd6", "#ce9178", "#dcdcaa", "#b5cea8", "#78a867"],
            ("vscode-dark", false) => ["#0000cf", "#a31515", "#795e26", "#098658", "#008000"],
            (_, true) => ["#c1a4ff", "#93dbb6", "#82c1ff", "#ffbf85", "#93a7bd"],
            (_, false) => ["#774ab1", "#15714e", "#135da6", "#a44a18", "#607589"],
        };
        Theme::update(cx, |t| {
            t.background = p.paper;
            t.foreground = p.ink;
            t.border = p.rule;
            t.muted = p.chrome;
            t.muted_foreground = p.sub;
            t.accent = p.hover;
            t.accent_foreground = p.ink;
            t.popover = p.paper;
            t.popover_foreground = p.ink;
            t.list_hover = p.hover;
            t.list_active = p.selected;
            t.primary = p.accent;
            t.primary_hover = c(0x005f73, 0x79e3ef);
            t.primary_active = c(0x005063, 0x35bccf);
            t.primary_foreground = p.paper;
            t.button_primary = t.primary;
            t.button_primary_hover = t.primary_hover;
            t.button_primary_active = t.primary_active;
            t.button_primary_foreground = t.primary_foreground;
            t.caret = p.accent;
            t.ring = p.accent;
            t.selection = c(0x80d9eb, 0x308ca6).opacity(0.45);
            let theme = Arc::make_mut(&mut t.highlight_theme);
            theme.style.editor_background = Some(p.paper);
            theme.style.editor_foreground = Some(p.ink);
            theme.style.editor_gutter_background = Some(p.paper);
            theme.style.editor_active_line = Some(c(0xf0f8fa, 0x202f40));
            theme.style.editor_line_number = Some(c(0x667e92, 0x8196ac));
            theme.style.editor_active_line_number = Some(p.accent);
            let syntax = &mut theme.style.syntax;
            for (slot, color) in [
                &mut syntax.keyword,
                &mut syntax.string,
                &mut syntax.function,
                &mut syntax.number,
                &mut syntax.comment,
            ]
            .into_iter()
            .zip(colors)
            {
                if let Ok(style) = serde_json::from_value(serde_json::json!({"color":color})) {
                    *slot = Some(style);
                }
            }
            if self.layout.syntax_theme == "default" {
                for (slot, color) in [
                    (&mut syntax.title, p.accent),
                    (&mut syntax.type_, c(0x006d85, 0x67d8e7)),
                    (&mut syntax.property, c(0x35557b, 0xb2caf0)),
                    (&mut syntax.punctuation_list_marker, p.accent),
                ] {
                    if let Ok(style) = serde_json::from_value(serde_json::json!({"color":color})) {
                        *slot = Some(style);
                    }
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn migrated_physical_bounds_fit_the_intended_display() {
        let screen = Bounds::new(point(px(-1280.), px(0.)), size(px(1280.), px(720.)));
        let mut saved = WindowState {
            x: -1680,
            y: 120,
            width: 1350,
            height: 900,
            maximized: false,
            physical: true,
        };
        let bounds = fit(saved, screen, 1.5, Point::default()).unwrap();
        assert_eq!(bounds.origin, point(px(-1120.), px(80.)));
        assert_eq!(bounds.size, size(px(900.), px(600.)));
        saved.x = -1928;
        saved.y = -8;
        saved.width = 1936;
        saved.height = 1096;
        assert_eq!(fit(saved, screen, 1.5, Point::default()), Some(screen));
        saved.x = 6000;
        assert_eq!(fit(saved, screen, 1.5, Point::default()), None);
        let local = Bounds::new(Point::default(), size(px(1440.), px(900.)));
        saved.x = 3000;
        saved.y = 100;
        saved.width = 940;
        saved.height = 620;
        let retina = fit(saved, local, 2., point(px(1440.), px(0.))).unwrap();
        assert_eq!(retina.origin, point(px(60.), px(50.)));
        assert_eq!(retina.size, size(px(470.), px(310.)));
    }
}
