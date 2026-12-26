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

fn fit(bounds: Bounds<Pixels>, screen: Bounds<Pixels>) -> Bounds<Pixels> {
    let size = size(
        bounds.size.width.max(px(400.)).min(screen.size.width),
        bounds.size.height.max(px(300.)).min(screen.size.height),
    );
    Bounds::new(
        point(
            bounds
                .origin
                .x
                .max(screen.origin.x)
                .min(screen.right() - size.width),
            bounds
                .origin
                .y
                .max(screen.origin.y)
                .min(screen.bottom() - size.height),
        ),
        size,
    )
}

fn fit_display(
    saved: WindowState,
    displays: impl IntoIterator<Item = (DisplayId, Bounds<Pixels>, f32, Point<Pixels>)>,
) -> Option<(DisplayId, Bounds<Pixels>)> {
    let mut center = None;
    let mut corner = None;
    for (id, screen, scale, offset) in displays {
        let scale = if scale.is_finite() && scale > 0. {
            scale
        } else {
            1.
        };
        let original = Bounds::new(
            point(px(saved.x as f32 / scale), px(saved.y as f32 / scale)) - offset,
            size(
                px(saved.width as f32 / scale),
                px(saved.height as f32 / scale),
            ),
        );
        // Mixed-DPI logical displays can overlap. Prefer one that needs
        // no adjustment, then the original center. A maximized window's
        // top-left border can extend onto a different monitor.
        let bounds = fit(original, screen);
        if bounds == original {
            return Some((id, bounds));
        }
        if screen.contains(&original.center()) {
            center.get_or_insert((id, bounds));
        } else if screen.contains(&original.origin) {
            corner.get_or_insert((id, bounds));
        }
    }
    center.or(corner)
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
    let displays = cx.displays().into_iter().map(|display| {
        let (scale, offset) = if convert {
            legacy_screen(display.as_ref())
        } else {
            (1., Point::default())
        };
        (display.id(), display.visible_bounds(), scale, offset)
    });
    if let Some((id, bounds)) = fit_display(saved, displays) {
        return (restored(bounds), Some(id));
    }
    (restored(centered().get_bounds()), None)
}

fn logical_window(state: WindowBounds) -> Option<WindowState> {
    let bounds = state.get_bounds();
    if bounds.size.width < px(300.)
        || bounds.size.height < px(200.)
        || bounds.origin.x < px(-30000.)
    {
        return None;
    }
    // GPUI rounds logical placement to whole device pixels. Truncation on
    // the way back can subtract another logical pixel on every restart.
    Some(WindowState {
        x: f32::from(bounds.origin.x).round() as i32,
        y: f32::from(bounds.origin.y).round() as i32,
        width: f32::from(bounds.size.width).round() as u32,
        height: f32::from(bounds.size.height).round() as u32,
        maximized: matches!(state, WindowBounds::Maximized(_)),
        physical: false,
    })
}

#[cfg(any(windows, test))]
fn client_window(
    state: WindowBounds,
    client: Size<Pixels>,
    previous: Option<WindowState>,
    primary: bool,
) -> Option<WindowState> {
    // On a DPI change, GPUI 0.3 samples the border before SetWindowPos.
    // Its normal placement can therefore use the old border. WM_SIZE has
    // the actual client size, except while maximized or fullscreen.
    match state {
        WindowBounds::Windowed(bounds) => {
            // GPUI subtracts half the cached border on each side. Changing
            // just the size leaves the origin shifted by half the error.
            // Keep the frame centre when substituting the actual client.
            // The initial placement uses the default display's border,
            // even on a secondary screen. Preserve that offset when
            // saving a secondary placement for the next launch.
            let origin = if primary {
                point(
                    bounds.origin.x + (bounds.size.width - client.width) * 0.5,
                    bounds.origin.y + (bounds.size.height - client.height) * 0.5,
                )
            } else {
                bounds.origin
            };
            logical_window(WindowBounds::Windowed(Bounds::new(origin, client)))
        }
        WindowBounds::Maximized(_) => {
            let mut saved = logical_window(state)?;
            if let Some(normal) = previous.filter(|p| !p.physical) {
                saved.width = normal.width;
                saved.height = normal.height;
            }
            Some(saved)
        }
        WindowBounds::Fullscreen(_) => logical_window(state),
    }
}

#[cfg(any(windows, test))]
fn startup_resize(
    target: Size<Pixels>,
    placement: Size<Pixels>,
    client: Size<Pixels>,
    scale: f32,
) -> Option<Size<Pixels>> {
    if target.to_device_pixels(scale) == client.to_device_pixels(scale) {
        return None;
    }
    // The placement and WM_SIZE describe the same outer frame. Their
    // difference cancels the cached border GPUI adds to resize requests.
    let request = size(
        target.width + (placement.width - client.width),
        target.height + (placement.height - client.height),
    );
    (request.width > px(0.) && request.height > px(0.)).then_some(request)
}

#[cfg(windows)]
pub(super) fn restore_client(target: WindowBounds, display: DisplayId, w: &mut Window, cx: &App) {
    // The Win32 backend first creates a default-positioned window. Moving
    // its initial placement to another DPI can apply WM_DPICHANGED's
    // suggested scale to dimensions already scaled for the target screen.
    // Correct once, while still windowed, so maximize keeps the right size.
    if let WindowBounds::Windowed(placement) = w.window_bounds()
        && w.display(cx).is_some_and(|d| d.id() == display)
        && let Some(request) = startup_resize(
            target.get_bounds().size,
            placement.size,
            w.bounds().size,
            w.scale_factor(),
        )
    {
        w.resize(request);
    }
    if matches!(target, WindowBounds::Maximized(_)) {
        // GPUI queues resize on its foreground executor.
        w.on_next_frame(|w, _| {
            if w.is_visible() && !w.is_maximized() {
                w.zoom_window();
            }
        });
    }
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

    pub(super) fn record_bounds(&mut self, w: &Window, _cx: &App) {
        #[cfg(windows)]
        let state = if w.is_visible() {
            let primary = w
                .display(_cx)
                .zip(_cx.primary_display())
                .is_some_and(|(a, b)| a.id() == b.id());
            client_window(
                w.window_bounds(),
                w.bounds().size,
                self.layout.window,
                primary,
            )
        } else {
            None
        };
        #[cfg(not(windows))]
        let state = logical_window(w.window_bounds());
        if let Some(saved) = state {
            self.layout.window = Some(saved);
        }
    }

    pub(super) fn tr(&self, zh: &'static str, en: &'static str) -> &'static str {
        if self.layout.locale == "en-US" {
            en
        } else {
            zh
        }
    }

    pub(super) fn remember(&mut self, p: &Path, cx: &App) {
        self.remember_batch(vec![p.to_owned()], cx);
    }

    // One native menu update per completed open request. Traverse from
    // the end so A, B, A still makes A most recent, just like opening those files individually.
    pub(super) fn remember_batch(&mut self, opened: Vec<PathBuf>, cx: &App) {
        if opened.is_empty() {
            return;
        }
        let mut seen = std::collections::HashSet::with_capacity(session::RECENT_LIMIT);
        let recent = opened
            .into_iter()
            .rev()
            .chain(self.layout.recent.iter().cloned())
            .filter(|path| seen.insert(session::recent_key(path)))
            .take(session::RECENT_LIMIT)
            .collect::<Vec<_>>();
        if recent == self.layout.recent {
            return;
        }
        self.layout.recent = recent;
        menus::native(&self.layout, cx);
    }

    pub(super) fn clear_recent(&mut self, cx: &mut Cx) {
        self.layout.skip_legacy_recent = true;
        self.layout.recent.clear();
        self.closed_paths.clear();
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
        menus::native(&self.layout, cx);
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
        // Match the legacy preset's type, property, tag and heading colors.
        // Provide contrasting variants when the shell uses the opposite mode.
        let [ty, property, tag, heading] = match self.layout.syntax_theme.as_str() {
            "vscode-dark" => [
                c(0x267f99, 0x4ec9b0),
                c(0x001080, 0x9cdcfe),
                c(0x267f99, 0x4ec9b0),
                c(0x001080, 0x9cdcfe),
            ],
            "github-light" => [
                c(0xd73a49, 0xff7b72),
                c(0x6f42c1, 0xd2a8ff),
                c(0x116329, 0x7ee787),
                c(0x24292e, 0xe6edf3),
            ],
            "dracula" => [
                c(0x067644, 0x50fa7b),
                c(0x006d85, 0x66d9ef),
                c(0xa11976, 0xff79c6),
                c(0x7741b1, 0xbd93f9),
            ],
            "nord" => [
                c(0x815e14, 0xebcb8b),
                c(0x176278, 0x88c0d0),
                c(0x90497c, 0xb48ead),
                c(0x465e88, 0x81a1c1),
            ],
            "tokyo-night" => [
                c(0x176478, 0x0db9d7),
                c(0x315caa, 0x7aa2f7),
                c(0x7241a3, 0xbb9af7),
                c(0x18586f, 0x89ddff),
            ],
            "xcode-light" => [
                c(0x522bb2, 0xdabaff),
                c(0x032f62, 0x6baa9f),
                c(0x23575c, 0xacf2e4),
                c(0x327a9e, 0x6bdfff),
            ],
            _ => [
                c(0x006d85, 0x67d8e7),
                c(0x35557b, 0xb2caf0),
                p.markup,
                p.accent,
            ],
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
            theme.style.editor_active_line = Some(c(0xf1f8f7, 0x232f36));
            theme.style.editor_line_number = Some(c(0x66798c, 0x8999af));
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
            let token =
                |color: Hsla| serde_json::from_value(serde_json::json!({"color":color})).ok();
            syntax.type_ = token(ty);
            syntax.constructor = syntax.type_;
            syntax.property = token(property);
            syntax.attribute = syntax.property;
            syntax.tag = token(tag);
            syntax.punctuation_list_marker = token(heading);
            syntax.link_text = syntax.punctuation_list_marker;
            syntax.link_uri = syntax.string;
            syntax.text_code_span = syntax.string;
            syntax.boolean = syntax.keyword;
            syntax.comment_doc = syntax.comment;
            syntax.title =
                serde_json::from_value(serde_json::json!({"color":heading, "font_weight":700}))
                    .ok();
            syntax.emphasis_strong =
                serde_json::from_value(serde_json::json!({"font_weight":700})).ok();
            syntax.emphasis =
                serde_json::from_value(serde_json::json!({"font_style":"italic"})).ok();
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    // Windows reports both the desktop origin and the extent divided by
    // each monitor's own DPI scale.
    fn desktop(saved: WindowState, reverse: bool) -> (DisplayId, Bounds<Pixels>) {
        let mut screens = [
            (DisplayId::new(1), -2560., -86., 1600., 1.5),
            (DisplayId::new(2), 0., 0., 1440., 1.25),
        ];
        if reverse {
            screens.reverse();
        }
        fit_display(
            saved,
            screens.map(|(id, x, y, height, scale)| {
                let screen = Bounds::new(
                    point(px(x / scale), px(y / scale)),
                    size(px(2560. / scale), px(height / scale)),
                );
                (
                    id,
                    screen,
                    if saved.physical { scale } else { 1. },
                    Point::default(),
                )
            }),
        )
        .unwrap()
    }

    #[test]
    fn mixed_dpi_stale_border_keeps_normal_window_center() {
        for (scale, dx, dy) in [(2., 10., 5.), (1., -10., -5.), (1.5, 4., 2.)] {
            let client = size(px(722.), px(499.));
            let placement = Bounds::new(
                point(px(600. - dx / (2. * scale)), px(270. - dy / (2. * scale))),
                size(
                    client.width + px(dx / scale),
                    client.height + px(dy / scale),
                ),
            );
            let saved =
                client_window(WindowBounds::Windowed(placement), client, None, true).unwrap();
            let secondary =
                client_window(WindowBounds::Windowed(placement), client, None, false).unwrap();
            assert_eq!(secondary.x, f32::from(placement.origin.x).round() as i32);
            assert_eq!(
                (saved.x, saved.y, saved.width, saved.height),
                (600, 270, 722, 499)
            );
        }
    }

    #[test]
    fn mixed_dpi_stale_border_preserves_client_size_when_maximized() {
        // WM_DPICHANGED 125% to 150%, and the return trip. GPUI used the
        // source monitor's border when converting the placement to pixels.
        for (scale, width, height, dx, dy) in
            [(1.5, 1080., 747., 4., 2.), (1.25, 901., 622., -4., -2.)]
        {
            let client = size(px(width / scale), px(height / scale));
            let placement = Bounds::new(
                Point::default(),
                size(px((width + dx) / scale), px((height + dy) / scale)),
            );
            let saved =
                client_window(WindowBounds::Windowed(placement), client, None, true).unwrap();
            let restored = client_window(
                WindowBounds::Maximized(placement),
                size(px(1900.), px(1100.)),
                Some(saved),
                true,
            )
            .unwrap();
            assert!(restored.maximized && !restored.physical);
            for state in [saved, restored] {
                assert!((state.width as f32 * scale - width).abs() <= 1.);
                assert!((state.height as f32 * scale - height).abs() <= 1.);
            }
        }
    }

    #[test]
    fn mixed_dpi_startup_undoes_a_second_scale_before_maximizing() {
        let scale = 1.5;
        let logical = |x, y| size(px(x / scale), px(y / scale));
        let target = logical(1080., 747.);
        let client = logical(1299., 899.);
        let placement = logical(1303., 901.);
        let request = startup_resize(target, placement, client, scale).unwrap();
        assert_eq!(
            request.to_device_pixels(scale),
            logical(1084., 749.).to_device_pixels(scale)
        );
        let actual = size(
            request.width - px(4. / scale),
            request.height - px(2. / scale),
        );
        assert_eq!(
            actual.to_device_pixels(scale),
            target.to_device_pixels(scale)
        );
        assert_eq!(startup_resize(target, request, actual, scale), None);
    }

    #[test]
    fn mixed_dpi_center_beats_a_border_on_the_negative_monitor() {
        let saved = WindowState {
            x: -8,
            y: -8,
            width: 2576,
            height: 1456,
            maximized: true,
            physical: true,
        };
        for reverse in [false, true] {
            let (id, bounds) = desktop(saved, reverse);
            assert_eq!(id, DisplayId::new(2));
            assert_eq!(bounds.origin, Point::default());
            let logical = logical_window(WindowBounds::Maximized(bounds)).unwrap();
            assert!(logical.maximized && !logical.physical);
            assert_eq!(desktop(logical, !reverse), (id, bounds));
        }
    }

    #[test]
    fn mixed_dpi_overlapping_logical_displays_prefer_an_unclipped_window() {
        // A higher-DPI screen to the right starts at logical x=1706.67,
        // overlapping the primary's 2048-wide logical coordinate range.
        let mut displays = [
            (
                DisplayId::new(1),
                Bounds::new(Point::default(), size(px(2048.), px(1152.))),
                1.,
                Point::default(),
            ),
            (
                DisplayId::new(2),
                Bounds::new(
                    point(px(2560. / 1.5), px(0.)),
                    size(px(2560. / 1.5), px(1000.)),
                ),
                1.,
                Point::default(),
            ),
        ];
        for (x, width, expected) in [(1720, 600, 2), (1600, 400, 1)] {
            let saved = WindowState {
                x,
                y: 50,
                width,
                height: 500,
                maximized: false,
                physical: false,
            };
            for _ in 0..2 {
                let (id, bounds) = fit_display(saved, displays).unwrap();
                assert_eq!(id, DisplayId::new(expected));
                assert_eq!(bounds.origin.x, px(x as f32));
                displays.reverse();
            }
        }
    }

    #[test]
    fn mixed_dpi_logical_restart_does_not_drift_after_device_pixel_rounding() {
        for (id, x, y, scale) in [(2, 102, 122, 1.25), (1, -1939, -43, 1.5)] {
            let saved = WindowState {
                x,
                y,
                width: 1002,
                height: 752,
                maximized: false,
                physical: true,
            };
            let (display, bounds) = desktop(saved, false);
            assert_eq!(display, DisplayId::new(id));
            let logical = logical_window(WindowBounds::Windowed(bounds)).unwrap();
            assert!(!logical.physical && !logical.maximized);
            let stored = serde_json::to_vec(&logical).unwrap();
            let first = desktop(serde_json::from_slice(&stored).unwrap(), true);
            assert_eq!(first.0, display);
            // Round through the same integer device-pixel representation as
            // GPUI's Windows placement and GetWindowPlacement callbacks.
            let actual = first.1.to_device_pixels(scale).to_pixels(scale);
            let next = logical_window(WindowBounds::Windowed(actual)).unwrap();
            assert_eq!(desktop(next, false), first);
            assert_eq!(logical.x, (x as f32 / scale).round() as i32);
            assert_eq!(logical.y, (y as f32 / scale).round() as i32);
        }
    }

    #[test]
    fn migrated_physical_bounds_fit_the_intended_display() {
        let fit = |saved, screen, scale, offset| {
            fit_display(saved, [(DisplayId::new(1), screen, scale, offset)])
                .map(|(_, bounds)| bounds)
        };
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
