use super::*;
use component::input::TabSize;
use session::WindowState;

pub(super) fn window_bounds(layout: &Layout, fallback: Size<Pixels>, cx: &App) -> WindowBounds {
    let centered = || WindowBounds::centered(None, fallback, cx);
    let Some(saved) = layout.window.filter(|_| !cfg!(feature = "bench")) else {
        return centered();
    };
    // WebView-era snapshots used physical pixels. Avoid guessing which output
    // they came from if the user has since changed the monitor arrangement.
    if saved.physical {
        return centered();
    }
    let origin = point(px(saved.x as f32), px(saved.y as f32));
    for display in cx.displays() {
        let screen = display.visible_bounds();
        if screen.contains(&origin) {
            let size = size(
                px(saved.width.max(660) as f32).min(screen.size.width),
                px(saved.height.max(400) as f32).min(screen.size.height),
            );
            let bounds = Bounds::new(
                point(
                    origin.x.min(screen.right() - size.width),
                    origin.y.min(screen.bottom() - size.height),
                ),
                size,
            );
            return if saved.maximized {
                WindowBounds::Maximized(bounds)
            } else {
                WindowBounds::Windowed(bounds)
            };
        }
    }
    centered()
}

impl Workspace {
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

    pub(super) fn remember(&mut self, p: &Path) {
        self.layout.recent.retain(|v| v != p);
        self.layout.recent.insert(0, p.to_owned());
        self.layout.recent.truncate(20);
    }

    pub(super) fn tab_size(&self) -> TabSize {
        TabSize {
            tab_size: self.layout.tab_size.unwrap_or(4),
            hard_tabs: false,
        }
    }

    pub(super) fn settings_changed(&mut self, w: &mut Window, cx: &mut Cx) {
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

    // Preserve the legacy theme IDs. Only syntax accents change, so each
    // palette retains the shell's contrast and selection colors.
    pub(super) fn color_syntax(&self, cx: &mut App) {
        let dark = cx.theme().is_dark();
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
            _ => return,
        };
        Theme::update(cx, |t| {
            let theme = Arc::make_mut(&mut t.highlight_theme);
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
        });
    }
}
