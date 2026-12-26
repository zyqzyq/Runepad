use super::*;
use component::{
    Selectable, Sizable,
    button::{Button, ButtonVariants},
    h_flex,
    input::Input,
    tooltip::Tooltip,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use ui::tool;

#[derive(Clone, Copy)]
enum Action {
    Scope(Scope),
    Case,
    Mode(Mode),
    Context,
    ResetFolder,
}

fn chip(
    id: &'static str,
    label: &'static str,
    hint: &'static str,
    selected: bool,
    p: Palette,
    action: Action,
    cx: &mut Cx,
) -> Button {
    Button::new(id)
        .small()
        .compact()
        .ghost()
        .label(label)
        .accessibility_label(hint)
        .selected(selected)
        .toggled(selected)
        .tooltip(hint)
        .when(selected, |b| b.bg(p.selected).text_color(p.accent))
        .on_click(cx.listener(move |s, _, w, cx| {
            if s.composing(cx) {
                return;
            }
            if let Some(panel) = &mut s.explore.panel {
                match action {
                    Action::Scope(scope) => panel.scope = scope,
                    Action::Case => panel.options.sensitive = !selected,
                    Action::Mode(mode) => {
                        panel.options.mode = if selected { Mode::Literal } else { mode }
                    }
                    Action::Context => panel.options.context = !selected,
                    Action::ResetFolder => panel.options.folder = None,
                }
                panel.query.focus_handle(cx).focus(w, cx);
                s.run_explore(cx);
            }
        }))
}

// Only shape a bounded excerpt near the first match, not an entire log line.
// Clipboard extraction still uses the complete selected lines.
fn excerpt(row: &engine::Hit, p: Palette) -> StyledText {
    let line = &row.line;
    let at = row.spans.first().map_or(0, |(span, _)| span.start);
    let start = line.floor_char_boundary(at.saturating_sub(54));
    let end = line.ceil_char_boundary((start + 512).min(line.len()));
    let prefix = if start > 0 { "…" } else { "" };
    let mut snippet = format!("{prefix}{}", &line[start..end]);
    if end < line.len() {
        snippet.push('…');
    }
    let palette = colors(p);
    StyledText::new(snippet).with_highlights(row.spans.iter().filter_map(|(span, color)| {
        let lo = span.start.max(start);
        let hi = span.end.min(end);
        if lo >= hi {
            return None;
        }
        let ink = palette[*color];
        Some((
            lo - start + prefix.len()..hi - start + prefix.len(),
            HighlightStyle {
                color: Some(ink),
                background_color: Some(ink.opacity(0.14)),
                font_weight: Some(FontWeight::SEMIBOLD),
                ..Default::default()
            },
        ))
    }))
}

impl Workspace {
    fn result_row(&self, index: usize, p: Palette, cx: &mut Cx) -> Option<AnyElement> {
        let panel = self.explore.panel.as_ref()?;
        let row = panel.report.rows.get(index)?;
        let selected = index == panel.selected;
        let path = row.source.title.clone();
        let first = index == 0 || !Arc::ptr_eq(&row.source, &panel.report.rows[index - 1].source);
        let file_label = if row.number == 0 {
            path.clone()
        } else {
            format!("{} · {}", path, row.number)
        };
        let hint = file_label.clone();
        let source = row.source.clone();
        let item = v_flex()
            .id(("explore-hit", index))
            .role(Role::ListBoxOption)
            .aria_label(file_label)
            .aria_selected(selected)
            .h(px(
                if panel.scope == Scope::Open || panel.scope == Scope::Folders {
                    46.
                } else {
                    28.
                },
            ))
            .w_full()
            .justify_center()
            .px_2()
            .rounded_md()
            .cursor_pointer()
            .overflow_hidden()
            .when(selected, |el| el.bg(p.selected))
            .when(!selected, |el| el.hover(move |s| s.bg(p.hover)))
            .tooltip(move |w, cx| Tooltip::new(hint.clone()).build(w, cx))
            .when(matches!(panel.scope, Scope::Open | Scope::Folders), |el| {
                el.child(
                    div()
                        .truncate()
                        .text_size(px(11.))
                        .text_color(if first { p.accent } else { p.sub })
                        .when(first, |l| l.font_weight(FontWeight::SEMIBOLD))
                        .child(path),
                )
            })
            .child(
                h_flex()
                    .w_full()
                    .gap_2()
                    .when(row.number > 0, |el| {
                        el.child(
                            div()
                                .min_w(px(44.))
                                .text_right()
                                .text_color(p.sub)
                                .text_size(px(12.))
                                .child(row.number.to_string()),
                        )
                    })
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .when(row.spans.is_empty() && panel.location.is_none(), |el| {
                                el.text_color(p.sub)
                            })
                            .child(excerpt(row, p)),
                    ),
            )
            .on_click(cx.listener(move |s, _, w, cx| {
                // A pending click belongs to the rendered result set.
                if s.explore
                    .panel
                    .as_ref()
                    .and_then(|p| p.report.rows.get(index))
                    .is_some_and(|h| Arc::ptr_eq(&h.source, &source))
                {
                    s.choose_result(index, w, cx);
                }
            }));
        Some(item.into_any_element())
    }

    pub(crate) fn render_explore(
        &self,
        viewport: Size<Pixels>,
        p: Palette,
        cx: &mut Cx,
    ) -> impl IntoElement {
        let overlay = v_flex()
            .absolute()
            .inset_0()
            .occlude()
            .items_center()
            .justify_center()
            .bg(rgba(0x0a18241e));
        let Some(panel) = &self.explore.panel else {
            return overlay;
        };
        // Like the tab switcher, do not let editor bindings consume a
        // selection keystroke intended for the native input method.
        macro_rules! protect_mark {
            ($($action:ident),+) => {
                overlay$(.capture_action(cx.listener(|s, _: &input::$action, _, cx| {
                    if s.composing(cx) {cx.stop_propagation();}
                })))+
            };
        }
        let overlay = protect_mark!(
            Undo,
            Redo,
            Backspace,
            Delete,
            Cut,
            Paste,
            DeleteToBeginningOfLine,
            DeleteToEndOfLine,
            DeleteToNextWordEnd,
            DeleteToPreviousWordStart,
            IndentInline,
            OutdentInline
        )
        .capture_key_down(cx.listener(|s, event: &KeyDownEvent, _, cx| {
            if !event.prefer_character_input
                && s.explore.composing(cx)
                && ((event.keystroke.modifiers == Modifiers::default()
                    && (event.keystroke.key == "space"
                        || matches!(event.keystroke.key.as_bytes(), [b'0'..=b'9'])))
                    || event.keystroke.key == "tab")
            {
                cx.stop_propagation();
            }
        }));
        let scope = panel.scope;
        let options = &panel.options;
        let report = &panel.report;
        let choices = panel.location.is_some();
        let title = self.tr("跨文件查找", "Search files");
        let busy = panel.job.is_some();
        let names = scope == Scope::Names;
        let folders = matches!(scope, Scope::Folders | Scope::Names);
        let lines = scope == Scope::Lines;
        let narrow = viewport.width < px(545.);
        let note = if let Some(s) = panel.note {
            s.to_owned()
        } else if busy {
            self.tr("查找中…", "Searching…").to_owned()
        } else if options.query.is_empty() {
            if options.mode == Mode::Keywords {
                self.tr(
                    "用 | 分隔关键词，如 ERROR|WARN|INFO",
                    "Separate keywords with |, e.g. ERROR|WARN|INFO",
                )
                .to_owned()
            } else {
                self.tr(
                    "输入内容开始查找，↑ ↓ 选择，回车跳转",
                    "Type to search · ↑ ↓ Select · Enter Open",
                )
                .to_owned()
            }
        } else {
            let mut s = format!(
                "{} {}",
                report.matches,
                if names {
                    self.tr("个文件", "files")
                } else {
                    self.tr("个匹配行", "matching lines")
                }
            );
            if report.skipped != 0 {
                s.push_str(&format!(
                    " · {} {}",
                    report.skipped,
                    self.tr("项跳过", "skipped")
                ));
            }
            if report.limited {
                s.push_str(self.tr(" · 仅显示部分结果", " · Partial results"));
            }
            if report.marks_limited {
                s.push_str(self.tr(" · 部分高亮", " · Partial highlights"));
            }
            s
        };
        let summary = if report.rows.is_empty() {
            self.tr("Esc 关闭", "Esc to close").to_owned()
        } else if report.limited {
            format!("{} · {}", self.tr("部分结果", "Partial"), report.matches)
        } else {
            note.clone()
        };
        let weak = cx.weak_entity();
        let list = uniform_list("explore-results", report.rows.len(), move |range, _, cx| {
            weak.update(cx, |s, cx| {
                range
                    .filter_map(|i| s.result_row(i, p, cx))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default()
        })
        .track_scroll(&panel.scroll)
        .w_full()
        .h_full();

        let tabs = [
            ("scope-folders", self.tr("目录", "Folders"), Scope::Folders),
            ("scope-tabs", self.tr("已打开", "Open tabs"), Scope::Open),
            ("scope-names", self.tr("文件名", "Names"), Scope::Names),
            (
                "scope-lines",
                self.tr("匹配行", "Filter lines"),
                Scope::Lines,
            ),
        ];
        let head = h_flex()
            .gap_1()
            .px_2()
            .py_1()
            .bg(p.chrome)
            .border_b_1()
            .border_color(p.rule)
            .when(!choices, |row| {
                row.children(tabs.into_iter().map(|(id, label, value)| {
                    chip(
                        id,
                        label,
                        label,
                        scope == value,
                        p,
                        Action::Scope(value),
                        cx,
                    )
                }))
            })
            .when(choices, |row| row.child(self.tr("选择文件", "Select file")))
            .child(div().flex_1())
            .child(
                tool("explore-close", "x", self.tr("关闭", "Close"))
                    .on_click(cx.listener(|s, _, w, cx| s.dismiss_explore(w, cx))),
            );
        let query = h_flex()
            .gap_1()
            .px_2()
            .py_1()
            .child(
                div().flex_1().min_w_0().child(
                    Input::new(&panel.query)
                        .id("explore-query")
                        .aria_label(title)
                        .readonly(choices)
                        .cleanable(!choices && !self.explore.composing(cx))
                        .small(),
                ),
            )
            .when(!choices, |row| {
                row.child(chip(
                    "explore-case",
                    "Aa",
                    self.tr("区分大小写", "Match case"),
                    options.sensitive,
                    p,
                    Action::Case,
                    cx,
                ))
                .child(chip(
                    "explore-regex",
                    ".*",
                    self.tr("正则表达式", "Regular expression"),
                    options.mode == Mode::Regex,
                    p,
                    Action::Mode(Mode::Regex),
                    cx,
                ))
                .child(chip(
                    "explore-keywords",
                    self.tr("多色", "A|B"),
                    self.tr("用 | 分隔 1–6 个关键词", "Separate 1–6 keywords with |"),
                    options.mode == Mode::Keywords,
                    p,
                    Action::Mode(Mode::Keywords),
                    cx,
                ))
                .when(!names, |row| {
                    row.child(chip(
                        "explore-context",
                        "±2",
                        self.tr("前后各两行", "Two context lines"),
                        options.context,
                        p,
                        Action::Context,
                        cx,
                    ))
                })
                .child(
                    tool(
                        "explore-reload",
                        if busy { "square" } else { "refresh-cw" },
                        if busy {
                            self.tr("停止", "Stop")
                        } else {
                            self.tr("重新查找", "Refresh")
                        },
                    )
                    .on_click(cx.listener(move |s, _, _, cx| {
                        if s.composing(cx) {
                            return;
                        }
                        let stopped = s.tr("已停止", "Stopped");
                        if let Some(panel) = &mut s.explore.panel {
                            if panel.job.is_some() {
                                panel.cancel();
                                panel.note = Some(stopped);
                                cx.notify();
                            } else {
                                s.run_explore(cx);
                            }
                        }
                    })),
                )
            });
        let body = v_flex()
            .id("explore-panel")
            .test_support()
            .role(Role::Dialog)
            .aria_label(title)
            .w((viewport.width - px(20.)).min(px(850.)))
            .h((viewport.height - px(20.)).min(px(575.)))
            .rounded_lg()
            .overflow_hidden()
            .shadow_lg()
            .bg(p.paper)
            .text_color(p.ink)
            .border_1()
            .border_color(p.rule)
            .text_size(px(13.))
            .capture_action(cx.listener(|s, _: &input::Escape, w, cx| {
                cx.stop_propagation();
                s.dismiss_explore(w, cx)
            }))
            .capture_action(cx.listener(|s, _: &input::MoveUp, _, cx| {
                cx.stop_propagation();
                s.step_result(false, cx)
            }))
            .capture_action(cx.listener(|s, _: &input::MoveDown, _, cx| {
                cx.stop_propagation();
                s.step_result(true, cx)
            }))
            .capture_action(cx.listener(|s, _: &input::Enter, w, cx| {
                if let Some(p) = &s.explore.panel
                    && (p.query.focus_handle(cx).is_focused(w)
                        || p.filter.focus_handle(cx).is_focused(w))
                {
                    cx.stop_propagation();
                    s.choose_result(p.selected, w, cx);
                }
            }))
            .capture_any_mouse_down(cx.listener(|s, _, w, cx| {
                if s.composing(cx) {
                    w.prevent_default();
                    cx.stop_propagation();
                }
            }))
            .on_mouse_down_out(cx.listener(|s, _, w, cx| {
                w.prevent_default();
                cx.stop_propagation();
                s.dismiss_explore(w, cx);
            }))
            .child(head)
            .child(query)
            .when(!choices && !lines, |el| {
                el.child(
                    h_flex()
                        .px_2()
                        .pb_1()
                        .gap_1()
                        .when(folders, |row| {
                            let folder = options
                                .folder
                                .as_deref()
                                .map(menus::display_path)
                                .unwrap_or_else(|| self.tr("全部目录", "All folders").to_owned());
                            row.child(
                                tool(
                                    "explore-folder",
                                    "folder-open",
                                    self.tr("指定目录…", "Choose folder…"),
                                )
                                .on_click(cx.listener(|s, _, w, cx| s.choose_search_folder(w, cx))),
                            )
                            .child(
                                div()
                                    .id("search-path")
                                    .truncate()
                                    .max_w(if narrow { px(72.) } else { px(280.) })
                                    .text_size(px(12.))
                                    .text_color(p.sub)
                                    .child(folder.clone())
                                    .tooltip(move |w, cx| {
                                        Tooltip::new(folder.clone()).build(w, cx)
                                    }),
                            )
                            .when(options.folder.is_some(), |row| {
                                row.child(chip(
                                    "all-folders",
                                    "×",
                                    self.tr("重置目录", "Reset folder"),
                                    false,
                                    p,
                                    Action::ResetFolder,
                                    cx,
                                ))
                            })
                        })
                        .child(
                            div().flex_1().min_w_0().child(
                                Input::new(&panel.filter)
                                    .id("explore-mask")
                                    .aria_label(self.tr("文件筛选", "File filter"))
                                    .cleanable(!self.explore.composing(cx))
                                    .small(),
                            ),
                        ),
                )
            })
            .child(
                div()
                    .min_h_0()
                    .flex_1()
                    .w_full()
                    .p_1()
                    .id("explore-list")
                    .role(Role::ListBox)
                    .aria_label(title)
                    .when(!report.rows.is_empty(), |el| el.child(list))
                    .when(report.rows.is_empty(), |el| {
                        el.flex()
                            .items_center()
                            .justify_center()
                            .text_color(p.sub)
                            .child(note.clone())
                    }),
            )
            .child(
                h_flex()
                    .px_2()
                    .py_1()
                    .gap_1()
                    .bg(p.chrome)
                    .border_t_1()
                    .border_color(p.rule)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(12.))
                            .text_color(p.sub)
                            .child(summary),
                    )
                    .when(!choices && !names && report.matches > 0, |row| {
                        row.child(
                            Button::new("copy-matches")
                                .small()
                                .compact()
                                .ghost()
                                .label(self.tr("复制行", "Copy lines"))
                                .on_click(cx.listener(|s, _, w, cx| s.collect_lines(false, w, cx))),
                        )
                        .child(
                            Button::new("open-matches")
                                .small()
                                .compact()
                                .ghost()
                                .label(self.tr("新标签", "New tab"))
                                .on_click(cx.listener(|s, _, w, cx| s.collect_lines(true, w, cx))),
                        )
                        .when(lines, |row| {
                            row.child(
                                Button::new("pin-marks")
                                    .small()
                                    .compact()
                                    .ghost()
                                    .label(self.tr("高亮", "Highlight"))
                                    .on_click(cx.listener(|s, _, w, cx| s.pin_highlights(w, cx))),
                            )
                        })
                    })
                    .when(self.explore.marks.is_some(), |row| {
                        row.child(
                            Button::new("clear-marks")
                                .small()
                                .compact()
                                .ghost()
                                .label(self.tr("清除高亮", "Unmark"))
                                .on_click(cx.listener(|s, _, _, cx| {
                                    s.explore.clear_marks(cx);
                                    cx.notify();
                                })),
                        )
                    }),
            )
            .child(
                component::live_region::LiveRegion::new("explore-live", note)
                    .absolute()
                    .size_0()
                    .overflow_hidden(),
            );
        overlay.child(body)
    }
}
