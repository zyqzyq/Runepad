//! Only Apply and OK promote pending preferences to the workspace. A checkpoint
//! or a forwarded open request while this dialog is up still uses live state.
use super::*;
use component::{
    Selectable, Sizable, WindowExt,
    button::{Button, ButtonVariants},
    h_flex,
    menu::{DropdownMenu, PopupMenuItem},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder;

struct Settings {
    owner: WeakEntity<Workspace>,
    draft: Layout,
    // Resolve fallback fonts only on open or reset, never while painting.
    preview_font: SharedString,
}

impl Workspace {
    pub(super) fn settings_dialog(&self, w: &mut Window, cx: &mut Cx) {
        if self.composing(cx) || w.has_active_dialog(cx) {
            return;
        }
        let owner = cx.weak_entity();
        let pending = cx.new(|_| Settings {
            owner: owner.clone(),
            draft: self.layout.clone(),
            preview_font: self.editor_font.clone(),
        });
        w.open_dialog(cx, move |dialog, w, cx| {
            let title = owner
                .read_with(cx, |s, _| s.tr("设置", "Settings"))
                .unwrap_or("Runepad");
            let apply = pending.clone();
            dialog
                .centered()
                .width(px(460.))
                .p(px(20.))
                .title(title)
                .child(pending.clone())
                .footer(Settings::footer(
                    &pending,
                    w.viewport_size().width < px(500.),
                    cx,
                ))
                .on_ok(move |_, w, cx| apply.update(cx, |s, cx| s.apply(w, cx)))
        });
    }
}

impl Settings {
    fn apply(&self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        self.owner
            .update(cx, |s, cx| {
                if s.composing(cx) {
                    return false;
                }
                let from = &self.draft;
                let to = &mut s.layout;
                to.font_family.clone_from(&from.font_family);
                to.font_fallbacks.clone_from(&from.font_fallbacks);
                to.font_size = from.font_size;
                to.mode = from.mode;
                to.syntax_theme.clone_from(&from.syntax_theme);
                to.locale.clone_from(&from.locale);
                to.tab_size = from.tab_size;
                to.line_numbers = from.line_numbers;
                s.settings_changed(w, cx);
                true
            })
            .unwrap_or(false)
    }

    // Kit scrolls the dialog body separately, leaving these actions in reach.
    fn footer(pending: &Entity<Self>, compact: bool, cx: &App) -> Div {
        let tr = |zh: &'static str, en: &'static str| {
            pending
                .read(cx)
                .owner
                .read_with(cx, |s, _| s.tr(zh, en))
                .unwrap_or(en)
        };
        let reset = pending.clone();
        let apply = pending.clone();
        let ok = pending.clone();
        let reset_label = tr("恢复默认值", "Reset Defaults");
        h_flex()
            .border_t_1()
            .border_color(ui::Palette::new(cx).rule)
            .pt_3()
            .gap_2()
            .child(
                Button::new("settings-reset")
                    .ghost()
                    .icon(ui::icon("rotate-ccw"))
                    .accessibility_label(reset_label)
                    .when(compact, |b| b.tooltip(reset_label))
                    .when(!compact, |b| b.label(reset_label))
                    .on_click(move |_, _, cx| {
                        reset.update(cx, |s, cx| {
                            s.draft = Layout::default();
                            s.preview_font = Workspace::resolve_font(&s.draft, cx);
                            cx.notify();
                        });
                    }),
            )
            .child(div().flex_1())
            .child(
                Button::new("settings-close")
                    .ghost()
                    .label(tr("关闭", "Close"))
                    .on_click(|_, w, cx| w.close_dialog(cx)),
            )
            .child(
                Button::new("settings-apply")
                    .outline()
                    .min_w(px(70.))
                    .label(tr("应用", "Apply"))
                    .on_click(move |_, w, cx| {
                        apply.update(cx, |s, cx| {
                            s.apply(w, cx);
                            cx.notify();
                        });
                    }),
            )
            .child(
                Button::new("settings-ok")
                    .primary()
                    .min_w(px(70.))
                    .label(tr("确定", "OK"))
                    .on_click(move |_, w, cx| {
                        if ok.update(cx, |s, cx| s.apply(w, cx)) {
                            w.close_dialog(cx);
                        }
                    }),
            )
    }
}

impl Render for Settings {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tr = |zh: &'static str, en: &'static str| {
            self.owner.read_with(cx, |s, _| s.tr(zh, en)).unwrap_or(en)
        };
        let p = ui::Palette::new(cx);
        let compact = w.viewport_size().width < px(500.);
        let field_width = if compact { px(202.) } else { px(270.) };
        let d = &self.draft;
        let themes = [
            (
                "theme-system",
                Mode::System,
                "monitor",
                tr("跟随系统", "System"),
            ),
            ("theme-light", Mode::Light, "sun", tr("浅色", "Light")),
            ("theme-dark", Mode::Dark, "moon", tr("深色", "Dark")),
        ];
        let theme = tr("主题", "Theme");
        let modes = h_flex()
            .p(px(3.))
            .rounded_md()
            .bg(p.chrome)
            .children(themes.map(|(id, mode, glyph, label)| {
                let active = d.mode == mode;
                Button::new(id)
                    .small()
                    .ghost()
                    .w((field_width - px(6.)) / 3.)
                    .px_1()
                    .h(px(28.))
                    .label(label)
                    .when(!compact, |b| b.icon(ui::icon(glyph)))
                    .accessibility_label(format!("{theme} · {label}"))
                    .selected(active)
                    .toggled(active)
                    .when(active, |b| b.bg(p.selected).text_color(p.accent))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.draft.mode = mode;
                        cx.notify();
                    }))
            }));
        let mut body = v_flex()
            .flex_shrink_0()
            .font(ui_font(cx.theme().font_family.clone()))
            .text_size(px(14.))
            .pt_2()
            .gap_3()
            .child(h_flex().justify_between().child(theme).child(modes));
        let languages = ["简体中文", "English"];
        let default = tr("默认", "Default");
        let preview = tr("字体预览", "Preview");
        for (id, title, values, current) in [
            (
                "locale",
                tr("界面语言", "Language"),
                languages.as_slice(),
                languages[usize::from(d.locale == "en-US")].to_owned(),
            ),
            (
                "font",
                tr("编辑字体", "Editor Font"),
                &[
                    "Cascadia Mono",
                    "Consolas",
                    "JetBrains Mono",
                    "Fira Code",
                    "Courier New",
                    "Menlo",
                    "DejaVu Sans Mono",
                    "monospace",
                ],
                d.font_family.clone(),
            ),
            (
                "size",
                tr("字号", "Font Size"),
                &["12", "13", "14", "15", "16", "18", "20", "24", "28", "32"],
                d.font_size.to_string(),
            ),
            (
                "syntax",
                tr("语法配色", "Syntax Palette"),
                session::SYNTAX_THEMES,
                d.syntax_theme.clone(),
            ),
            (
                "indent",
                tr("缩进空格", "Indent Width"),
                &["2", "4", "8"],
                d.tab_size.unwrap_or(4).to_string(),
            ),
        ] {
            let weak = cx.weak_entity();
            let label = move |value: &str| match (id, value) {
                ("syntax", "default") => default.to_owned(),
                ("syntax", "vscode-dark") => "VS Code Dark".to_owned(),
                ("syntax", "github-light") => "GitHub Light".to_owned(),
                ("syntax", "dracula") => "Dracula".to_owned(),
                ("syntax", "nord") => "Nord".to_owned(),
                ("syntax", "tokyo-night") => "Tokyo Night".to_owned(),
                ("syntax", "xcode-light") => "Xcode Light".to_owned(),
                ("size", _) => format!("{value} px"),
                _ => value.to_owned(),
            };
            let choices = values.to_vec();
            let text = label(&current);
            body = body.child(
                h_flex().justify_between().child(title).child(
                    Button::new(id)
                        .outline()
                        .w(field_width)
                        .accessibility_label(format!("{title} · {text}"))
                        .label(text)
                        .dropdown_caret(true)
                        .dropdown_menu(move |mut menu, _, _| {
                            for (index, &value) in choices.iter().enumerate() {
                                let weak = weak.clone();
                                menu = menu.item(
                                    PopupMenuItem::new(label(value))
                                        .checked(value == current)
                                        .on_click(move |_, _, cx| {
                                            let _ = weak.update(cx, |settings, cx| {
                                                let d = &mut settings.draft;
                                                match id {
                                                    "font" => {
                                                        d.font_family = value.to_owned();
                                                        d.font_fallbacks.clear();
                                                        settings.preview_font = value.into();
                                                    }
                                                    "size" => {
                                                        d.font_size = value.parse().unwrap_or(14)
                                                    }
                                                    "syntax" => d.syntax_theme = value.to_owned(),
                                                    "indent" => d.tab_size = value.parse().ok(),
                                                    _ => {
                                                        d.locale = ["zh-CN", "en-US"][index].into()
                                                    }
                                                }
                                                cx.notify();
                                            });
                                        }),
                                );
                            }
                            menu.scrollable(true)
                        }),
                ),
            );
            if id == "size" {
                body = body.child(
                    h_flex()
                        .rounded_md()
                        .bg(p.chrome)
                        .px_3()
                        .py_2()
                        .min_h(px(46.))
                        .child(
                            div()
                                .flex_1()
                                .text_size(px(12.))
                                .text_color(p.sub)
                                .child(preview),
                        )
                        .child(
                            div()
                                .w(field_width - px(12.))
                                .min_w_0()
                                .truncate()
                                .font(ui_font(self.preview_font.clone()))
                                .text_size(px(d.font_size as f32))
                                .line_height(relative(1.3))
                                .child(tr("Aa 0O 1Il  中文", "Aa 0O 1Il  { }")),
                        ),
                );
            }
        }
        body
    }
}

#[cfg(all(test, feature = "ui-tests"))]
mod tests {
    use super::Mode;
    use gpui_kit::{AppContext, TestAppContext};

    #[gpui_kit::test]
    fn theme_buttons_stage_changes_until_applied(cx: &mut TestAppContext) {
        use gpui_kit::test::TestWindowExt;
        let app = crate::ui_tests::Fixture::new(cx, "draft");
        cx.update_window(app.window.into(), |_, w, cx| {
            app.view.update(cx, |s, cx| s.settings_dialog(w, cx));
        })
        .unwrap();
        app.render(cx);
        cx.update_window(app.window.into(), |_, w, cx| {
            w.click("theme-dark", cx);
            assert_eq!(app.view.read(cx).layout.mode, Mode::System);
            w.click("settings-apply", cx);
            assert_eq!(app.view.read(cx).layout.mode, Mode::Dark);
            w.click("theme-light", cx);
            w.click("settings-close", cx);
            assert_eq!(app.view.read(cx).layout.mode, Mode::Dark);
        })
        .unwrap();
        assert_eq!(app.text(cx), "draft");
    }
}
