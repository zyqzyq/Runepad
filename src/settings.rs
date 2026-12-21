//! Only Apply and OK promote pending preferences to the workspace. A checkpoint
//! or a forwarded open request while this dialog is up still uses live state.
use super::*;
use component::{
    Sizable, WindowExt,
    button::{Button, ButtonVariants},
    h_flex,
    menu::{DropdownMenu, PopupMenuItem},
    v_flex,
};

struct Settings {
    owner: WeakEntity<Workspace>,
    draft: Layout,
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
        });
        w.open_dialog(cx, move |dialog, _, cx| {
            let title = owner
                .read_with(cx, |s, _| s.tr("设置", "Settings"))
                .unwrap_or("Runepad");
            let apply = pending.clone();
            dialog
                .title(title)
                .child(pending.clone())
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
}

impl Render for Settings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tr = |zh: &'static str, en: &'static str| {
            self.owner.read_with(cx, |s, _| s.tr(zh, en)).unwrap_or(en)
        };
        let themes = [
            tr("跟随系统", "System"),
            tr("浅色", "Light"),
            tr("深色", "Dark"),
        ];
        let languages = ["简体中文", "English"];
        let d = &self.draft;
        let mut body = v_flex().gap_2();
        for (id, title, values, current) in [
            (
                "mode",
                tr("主题", "Theme"),
                themes.as_slice(),
                themes[match d.mode {
                    Mode::System => 0,
                    Mode::Light => 1,
                    Mode::Dark => 2,
                }]
                .to_owned(),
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
            (
                "locale",
                tr("界面语言", "Language"),
                languages.as_slice(),
                languages[usize::from(d.locale == "en-US")].to_owned(),
            ),
        ] {
            let weak = cx.weak_entity();
            let choices = values.to_vec();
            body = body.child(
                h_flex().justify_between().child(title).child(
                    Button::new(id)
                        .outline()
                        .small()
                        .w(px(198.))
                        .label(current.clone())
                        .icon(ui::icon("chevron-down"))
                        .dropdown_menu(move |mut menu, _, _| {
                            for (index, &value) in choices.iter().enumerate() {
                                let weak = weak.clone();
                                menu = menu.item(
                                    PopupMenuItem::new(value)
                                        .checked(value == current)
                                        .on_click(move |_, _, cx| {
                                            let _ = weak.update(cx, |settings, cx| {
                                                let d = &mut settings.draft;
                                                match id {
                                                    "mode" => {
                                                        d.mode =
                                                            [Mode::System, Mode::Light, Mode::Dark]
                                                                [index]
                                                    }
                                                    "font" => {
                                                        d.font_family = value.to_owned();
                                                        d.font_fallbacks.clear();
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
        }
        body.child(
            h_flex()
                .mt_2()
                .gap_2()
                .child(
                    Button::new("settings-reset")
                        .small()
                        .outline()
                        .label(tr("恢复默认值", "Reset Defaults"))
                        .on_click(cx.listener(|s, _, _, cx| {
                            s.draft = Layout::default();
                            cx.notify();
                        })),
                )
                .child(div().flex_1())
                .child(
                    Button::new("settings-close")
                        .small()
                        .outline()
                        .label(tr("关闭", "Close"))
                        .on_click(|_, w, cx| w.close_dialog(cx)),
                )
                .child(
                    Button::new("settings-apply")
                        .small()
                        .outline()
                        .label(tr("应用", "Apply"))
                        .on_click(cx.listener(|s, _, w, cx| {
                            s.apply(w, cx);
                            cx.notify();
                        })),
                )
                .child(
                    Button::new("settings-ok")
                        .small()
                        .primary()
                        .label(tr("确定", "OK"))
                        .on_click(cx.listener(|s, _, w, cx| {
                            if s.apply(w, cx) {
                                w.close_dialog(cx);
                            }
                        })),
                ),
        )
    }
}
