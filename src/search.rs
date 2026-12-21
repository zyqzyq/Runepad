//! A single per-tab panel. Kit paints literal highlights, but its current
//! highlight is not an editor selection. Use the live selection as the anchor
//! and apply validated ranges for every command, even after the panel closes.
mod engine;
mod keys;
mod preview;
use super::*;
use component::{
    Selectable, Sizable,
    button::{Button, ButtonVariants},
    h_flex,
    input::{self, Input, InputState, RopeExt},
    v_flex,
};
use engine::{Error, MAX_PATTERN, Operation, Options, Outcome};
pub(crate) use keys::Commands;

gpui_kit::actions!(runepad, [RegexFind, SelectMatches, GoToLine]);

pub(super) fn bind(cx: &mut App) {
    let mac = cfg!(target_os = "macos");
    cx.bind_keys([
        KeyBinding::new(
            if mac { "cmd-alt-f" } else { "ctrl-alt-f" },
            RegexFind,
            Some("Runepad"),
        ),
        KeyBinding::new(
            if mac {
                "cmd-alt-enter"
            } else {
                "ctrl-alt-enter"
            },
            SelectMatches,
            Some("Runepad"),
        ),
        KeyBinding::new(
            if mac { "cmd-alt-g" } else { "ctrl-alt-g" },
            GoToLine,
            Some("Runepad"),
        ),
    ]);
    keys::bind(cx);
}

pub(super) struct Panel {
    focus: FocusHandle,
    query: Entity<InputState>,
    replacement: Entity<InputState>,
    line: Option<Entity<InputState>>,
    options: Options,
    open: bool,
    request: u64,
    running: bool,
    preview: preview::Preview,
    _changed: Subscription,
}

impl Panel {
    pub(super) fn composing(&self, cx: &App) -> bool {
        self.open
            && (self.query.read(cx).is_composing()
                || self.replacement.read(cx).is_composing()
                || self
                    .line
                    .as_ref()
                    .is_some_and(|line| line.read(cx).is_composing()))
    }

    pub(super) fn visible(&self) -> bool {
        self.open
    }

    // Kit rejects whole-word punctuation adjacent to a word. Use the same
    // ranges as navigation for these queries as well as regular expressions.
    fn custom_preview(&self, cx: &App) -> bool {
        if self.options.regex {
            return true;
        }
        if !self.options.word {
            return false;
        }
        let raw = self.query.read(cx).value();
        !raw.starts_with(engine::word_char)
            || !raw.ends_with(engine::word_char)
            || raw.contains('\\')
    }

    pub(super) fn deactivate(&mut self, cx: &mut Cx) {
        self.cancel();
        self.preview.reset(cx);
    }

    fn cancel(&mut self) {
        self.request += 1;
        self.running = false;
    }
}

impl Workspace {
    fn panel(&mut self, w: &mut Window, cx: &mut Cx) -> &mut Panel {
        let tab = &mut self.tabs[self.layout.active];
        let id = tab.id;
        tab.search.get_or_insert_with(|| {
            let query = cx.new(|cx| InputState::new(w, cx));
            let changed = cx.subscribe(&query, move |s, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change)
                    && s.tabs.get(s.layout.active).is_some_and(|t| t.id == id)
                {
                    s.highlight(cx);
                }
            });
            Panel {
                preview: preview::Preview::new(&tab.editor, cx),
                focus: cx.focus_handle(),
                query,
                replacement: cx.new(|cx| InputState::new(w, cx)),
                options: Options::default(),
                line: None,
                open: false,
                request: 0,
                running: false,
                _changed: changed,
            }
        })
    }

    fn highlight(&mut self, cx: &mut Cx) {
        let tab = &mut self.tabs[self.layout.active];
        let Some(panel) = tab.search.as_mut() else {
            return;
        };
        let raw = panel.query.read(cx).value();
        let opts = panel.options;
        let custom = panel.custom_preview(cx);
        panel.preview.reset(cx);
        tab.editor.update(cx, |s, cx| {
            s.set_selection_focus(panel.open.then(|| panel.focus.clone()), cx);
            if panel.open && panel.line.is_none() && !custom && raw.len() <= MAX_PATTERN {
                s.set_search_whole_word(opts.word, cx);
                s.set_search_query(engine::unquote(&raw), !opts.case, cx);
            } else {
                s.close_search(cx);
            }
        });
        self.refresh_preview(cx);
        cx.notify();
    }

    pub(super) fn find(
        &mut self,
        replace: bool,
        regex: bool,
        toggle: bool,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        if self.composing(cx) {
            return;
        }
        let tab = &self.tabs[self.layout.active];
        if toggle
            && tab
                .search
                .as_ref()
                .is_some_and(|p| p.open && p.line.is_none())
        {
            return self.hide_search(w, cx);
        }
        let state = tab.editor.read(cx);
        let seed = (!state.selected_range().is_empty() && state.selected_range().len() <= 400)
            .then(|| state.selected_text().to_string())
            .filter(|s| s.encode_utf16().count() <= 100);
        let p = self.panel(w, cx);
        p.cancel();
        p.open = true;
        p.line = None;
        if regex {
            p.options.regex = true;
        }
        if let Some(seed) = seed {
            let value = if p.options.regex {
                regex::escape(&seed)
            } else {
                seed.replace('\\', "\\\\")
            };
            p.query
                .update(cx, |s, cx| s.set_value(value.replace('\n', "\\n"), w, cx));
        }
        let field = if replace { &p.replacement } else { &p.query };
        field.update(cx, |s, cx| {
            s.focus_handle(cx).focus(w, cx);
            s.select_all(w, cx);
        });
        self.highlight(cx);
    }

    fn go_to_line(&mut self, w: &mut Window, cx: &mut Cx) {
        if self.composing(cx) {
            return;
        }
        let row = self.tabs[self.layout.active]
            .editor
            .read(cx)
            .cursor_position()
            .line
            + 1;
        let input = cx.new(|cx| InputState::new(w, cx).default_value(row.to_string()));
        input.update(cx, |s, cx| {
            s.focus_handle(cx).focus(w, cx);
            s.select_all(w, cx);
        });
        let panel = self.panel(w, cx);
        panel.cancel();
        panel.line = Some(input);
        panel.open = true;
        self.highlight(cx);
    }

    fn jump(&mut self, w: &mut Window, cx: &mut Cx) {
        if self.composing(cx) {
            return;
        }
        let tab = &self.tabs[self.layout.active];
        let Some(line) = tab.search.as_ref().and_then(|p| p.line.as_ref()) else {
            return;
        };
        let state = tab.editor.read(cx);
        let Some(at) = line_offset(state.text(), state.cursor(), &line.read(cx).value()) else {
            return self.warn(
                self.tr(
                    "请输入行号、相对行数或百分比。",
                    "Enter a line, relative offset or percentage.",
                )
                .into(),
                cx,
            );
        };
        tab.editor.update(cx, |s, cx| {
            s.unfold_at(s.text().offset_to_position(at), cx);
            s.set_selected_range(at..at, cx);
        });
        self.hide_search(w, cx);
    }

    fn hide_search(&mut self, w: &mut Window, cx: &mut Cx) {
        if self.composing(cx) {
            return;
        }
        let tab = &mut self.tabs[self.layout.active];
        if let Some(p) = tab.search.as_mut() {
            p.open = false;
            p.preview.reset(cx);
            p.line = None;
            p.cancel();
        }
        tab.editor.update(cx, |s, cx| {
            s.set_selection_focus(None, cx);
            s.close_search(cx);
            s.focus_handle(cx).focus(w, cx);
        });
        cx.notify();
    }

    fn search_action(&mut self, op: Operation, w: &mut Window, cx: &mut Cx) {
        if self.composing(cx) {
            return;
        }
        let tab = &mut self.tabs[self.layout.active];
        let Some(panel) = tab
            .search
            .as_mut()
            .filter(|p| !p.query.read(cx).value().is_empty())
        else {
            return self.find(false, false, false, w, cx);
        };
        if panel.running || panel.line.is_some() {
            return;
        }
        let query = panel.query.read(cx).value();
        let replacement = panel.replacement.read(cx).value();
        let options = panel.options;
        let token = panel.request;
        let (id, rev) = (tab.id, tab.revision);
        let editor = tab.editor.read(cx);
        let rope = editor.text().clone();
        let selections = editor.selections();
        let cursor = editor.selected_range();
        panel.running = true;
        cx.notify();
        let work_query = query.clone();
        let work_replacement = replacement.clone();
        let work = cx.background_spawn(async move {
            engine::run(
                &rope.to_string(),
                &work_query,
                &work_replacement,
                cursor,
                op,
                options,
            )
        });
        cx.spawn_in(w, async move |weak, cx| {
            let result = work.await;
            let _ = weak.update_in(cx, |s, w, cx| {
                let Some(tab) = s.tabs.iter_mut().find(|t| t.id == id) else {
                    return;
                };
                let Some(panel) = tab.search.as_mut().filter(|p| p.request == token) else {
                    return;
                };
                panel.running = false;
                cx.notify();
                if panel.query.read(cx).value() != query
                    || panel.replacement.read(cx).value() != replacement
                    || panel.options != options
                    || tab.revision != rev
                    || tab.editor.read(cx).selections() != selections
                {
                    return;
                }
                let editor = tab.editor.clone();
                if s.tabs[s.layout.active].id != id || s.composing(cx) {
                    return;
                }
                s.notice = None;
                match result {
                    Err(e) => {
                        let msg = match e {
                            Error::Pattern(reason) => {
                                format!("{} · {reason}", s.tr("无法执行查询", "Cannot run search"))
                            }
                            Error::Group => s.tr("捕获组不存在。", "Unknown capture group.").into(),
                            Error::Output => s
                                .tr("替换结果超过 32 MiB。", "Replacement exceeds 32 MiB.")
                                .into(),
                            Error::Selections => s
                                .tr("最多同时选择 1024 处。", "Select up to 1024 matches.")
                                .into(),
                            Error::Matches => s
                                .tr(
                                    "匹配项过多，请缩小范围。",
                                    "Too many matches. Narrow the pattern.",
                                )
                                .into(),
                        };
                        s.warn(msg, cx);
                    }
                    Ok(None) => s.warn(s.tr("未找到匹配项", "No matches").into(), cx),
                    Ok(Some(Outcome::Select(ranges))) => {
                        editor.update(cx, |state, cx| {
                            if let Some(range) = ranges.first() {
                                state.unfold_at(state.text().offset_to_position(range.start), cx);
                            }
                            state.set_selections(
                                ranges.into_iter().map(|r| (r, false)).collect(),
                                cx,
                            );
                        });
                        if op == Operation::Select {
                            s.hide_search(w, cx);
                        }
                    }
                    Ok(Some(Outcome::Replace(range, text, next))) => {
                        editor.update(cx, |state, cx| {
                            state.set_selected_range(range, cx);
                            state.replace(text, w, cx);
                            if let Some(next) = next {
                                state.unfold_at(state.text().offset_to_position(next.start), cx);
                                state.set_selected_range(next, cx);
                            }
                        })
                    }
                    Ok(Some(Outcome::ReplaceAll(text, count))) => {
                        editor.update(cx, |state, cx| state.replace_all(text, w, cx));
                        // InputEvent::Change clears the preceding notice.
                        cx.defer_in(w, move |s, _, cx| {
                            if s.tabs
                                .get(s.layout.active)
                                .is_some_and(|t| t.id == id && t.revision == rev + 1)
                            {
                                s.notice =
                                    Some(format!("{} · {count}", s.tr("已替换", "Replaced")));
                                cx.notify();
                            }
                        });
                    }
                }
            });
        })
        .detach();
    }

    pub(super) fn search_keys(&self, root: Stateful<Div>, cx: &mut Cx) -> Stateful<Div> {
        let root = keys::actions(root, cx)
            .capture_action(cx.listener(|s, _: &input::Search, w, cx| {
                cx.stop_propagation();
                s.find(false, false, true, w, cx)
            }))
            .capture_action(cx.listener(|s, _: &input::Replace, w, cx| {
                cx.stop_propagation();
                s.find(true, false, true, w, cx)
            }))
            .on_action(cx.listener(|s, _: &RegexFind, w, cx| s.find(false, true, false, w, cx)))
            .on_action(cx.listener(|s, _: &GoToLine, w, cx| s.go_to_line(w, cx)))
            .on_action(
                cx.listener(|s, _: &SelectMatches, w, cx| {
                    s.search_action(Operation::Select, w, cx)
                }),
            )
            .on_action(
                cx.listener(|s, _: &ui::FindNext, w, cx| s.search_action(Operation::Next, w, cx)),
            )
            .on_action(cx.listener(|s, _: &ui::FindPrevious, w, cx| {
                s.search_action(Operation::Prev, w, cx)
            }));
        if self.tabs[self.layout.active]
            .search
            .as_ref()
            .is_some_and(Panel::visible)
        {
            root.capture_action(cx.listener(|s, _: &input::Escape, w, cx| {
                if !s.composing(cx) {
                    cx.stop_propagation();
                    s.hide_search(w, cx);
                }
            }))
        } else {
            root
        }
    }

    fn cycle_search(&mut self, w: &mut Window, cx: &mut Cx) {
        if self.composing(cx) {
            return;
        }
        if let Some(p) = &self.tabs[self.layout.active].search {
            let field = if p.query.focus_handle(cx).is_focused(w) {
                &p.replacement
            } else {
                &p.query
            };
            field.focus_handle(cx).focus(w, cx);
        }
    }

    pub(super) fn search_bar(&self, panel: &Panel, cx: &mut Cx) -> impl IntoElement {
        let close = ui::tool("rx-close", "x", self.tr("关闭", "Close"))
            .on_click(cx.listener(|s, _, w, cx| s.hide_search(w, cx)));
        let field = |id: &'static str, field: &Entity<InputState>, label: &'static str| {
            div()
                .flex_1()
                .min_w_0()
                .child(Input::new(field).id(id).small().aria_label(label))
        };
        let bar = v_flex()
            .track_focus(&panel.focus)
            .id("find-panel")
            .overflow_x_scroll()
            .flex_shrink_0()
            .px_2()
            .py_1()
            .gap_1()
            .border_b_1()
            .border_color(cx.theme().border)
            .capture_action(cx.listener(|s, action: &input::Enter, w, cx| {
                if s.composing(cx) {
                    return;
                }
                cx.stop_propagation();
                let Some(p) = &s.tabs[s.layout.active].search else {
                    return;
                };
                if p.line.is_some() {
                    return s.jump(w, cx);
                }
                let op = if p.replacement.focus_handle(cx).is_focused(w) {
                    Operation::Replace
                } else if action.shift {
                    Operation::Prev
                } else {
                    Operation::Next
                };
                s.search_action(op, w, cx);
            }));
        if let Some(line) = &panel.line {
            let label = self.tr("跳转到行", "Go to Line");
            return bar.child(
                h_flex()
                    .gap_1()
                    .child(label)
                    .child(field("goto-line", line, label))
                    .child(
                        Button::new("go")
                            .small()
                            .label(self.tr("跳转", "Go"))
                            .on_click(cx.listener(|s, _, w, cx| s.jump(w, cx))),
                    )
                    .child(close),
            );
        }

        let button = |id: &'static str, label: &'static str, op| {
            Button::new(id)
                .small()
                .ghost()
                .label(label)
                .on_click(cx.listener(move |s, _, w, cx| s.search_action(op, w, cx)))
        };
        let toggle = |id: &'static str,
                      label: &'static str,
                      hint: &'static str,
                      option: fn(&mut Options) -> &mut bool| {
            let mut options = panel.options;
            let selected = *option(&mut options);
            Button::new(id)
                .xsmall()
                .ghost()
                .label(label)
                .selected(selected)
                .toggled(selected)
                .tooltip(hint)
                .on_click(cx.listener(move |s, _, _, cx| {
                    if s.composing(cx) {
                        return;
                    }
                    if let Some(p) = &mut s.tabs[s.layout.active].search {
                        p.cancel();
                        *option(&mut p.options) = !selected;
                        s.highlight(cx);
                    }
                }))
        };
        let state = self.tabs[self.layout.active].editor.read(cx);
        let label = if panel.running {
            "…".to_owned()
        } else if panel.custom_preview(cx) {
            String::new()
        } else {
            let ranges = state.search_session().matcher.matched_ranges();
            let current = state.selected_range();
            let index = ranges
                .binary_search_by_key(&current.start, |r| r.start)
                .ok()
                .filter(|&i| ranges[i] == current)
                .map_or(0, |i| i + 1);
            format!("{index}/{}", ranges.len())
        };
        bar.capture_action(cx.listener(|s, _: &input::IndentInline, w, cx| {
            cx.stop_propagation();
            s.cycle_search(w, cx);
        }))
        .capture_action(cx.listener(|s, _: &input::OutdentInline, w, cx| {
            cx.stop_propagation();
            s.cycle_search(w, cx);
        }))
        .child(
            h_flex()
                .gap_1()
                .min_w(px(428.))
                .child(self.tr("查找", "Find"))
                .child(field("rx-query", &panel.query, self.tr("查找", "Find")))
                .child(toggle(
                    "rx-case",
                    "Aa",
                    self.tr("区分大小写", "Match Case"),
                    |o| &mut o.case,
                ))
                .child(toggle(
                    "rx-word",
                    "ab",
                    self.tr("全字匹配", "Whole Word"),
                    |o| &mut o.word,
                ))
                .child(toggle(
                    "rx-regex",
                    ".*",
                    self.tr("正则表达式", "Regular Expression"),
                    |o| &mut o.regex,
                ))
                .child(label)
                .child(button(
                    "rx-prev",
                    self.tr("上一个", "Previous"),
                    Operation::Prev,
                ))
                .child(button(
                    "rx-next",
                    self.tr("下一个", "Next"),
                    Operation::Next,
                ))
                .child(close),
        )
        .child(
            h_flex()
                .gap_1()
                .min_w(px(428.))
                .child(self.tr("替换", "Replace"))
                .child(field(
                    "rx-replacement",
                    &panel.replacement,
                    self.tr("替换为", "Replace with"),
                ))
                .child(button(
                    "rx-select",
                    self.tr("全选匹配", "Select All"),
                    Operation::Select,
                ))
                .child(button(
                    "rx-replace",
                    self.tr("替换选中", "Replace Selected"),
                    Operation::Replace,
                ))
                .child(button(
                    "rx-all",
                    self.tr("全部替换", "Replace All"),
                    Operation::ReplaceAll,
                )),
        )
    }
}

fn line_offset(text: &Rope, cursor: usize, input: &str) -> Option<usize> {
    let input = input.trim();
    let percent = input.ends_with('%');
    let input = input.strip_suffix('%').unwrap_or(input);
    let (number, column) = match input.split_once(':') {
        Some((n, c)) => (n, c.parse::<usize>().ok()?),
        None => (input, 0),
    };
    let current = text.offset_to_point(cursor).row as i64 + 1;
    let lines = text.lines_len() as i64;
    let mut target = if number.is_empty() {
        current
    } else {
        number.parse::<i64>().ok()?
    };
    if percent {
        target = (target as f64 / 100. * lines as f64).round() as i64;
    }
    if number.starts_with(['+', '-']) {
        target = current.saturating_add(target);
    }
    let row = target.clamp(1, lines) as usize - 1;
    let start = text.line_start_offset(row);
    let offset = text.offset_to_offset_utf16(start).saturating_add(column);
    Some(
        text.offset_utf16_to_offset(
            offset.min(text.offset_to_offset_utf16(text.line_end_offset(row))),
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::{Rope, line_offset};
    #[test]
    fn jump_relative_percent_and_utf16() {
        let text = Rope::from("a\nb\n中🙂文\nd");
        assert_eq!(line_offset(&text, 2, "+1:3"), Some(11));
        assert_eq!(line_offset(&text, 4, "-2"), Some(0));
        assert_eq!(line_offset(&text, 1, "50%"), Some(2));
        assert_eq!(line_offset(&text, 4, "9999:99"), Some(text.len()));
        assert_eq!(line_offset(&text, 0, "??"), None);
    }
}
