//! One panel per tab. Every command and preview reads the same source ranges.
//! Preview marks never replace the editor selection or change the undo history.
mod engine;
mod history;
#[cfg(all(test, feature = "ui-tests"))]
mod ime_tests;
mod keys;
mod preview;
use super::*;
use component::{
    Selectable, Sizable,
    button::{Button, ButtonVariants},
    h_flex,
    input::{self, Input, InputState, RopeExt, TextareaState},
    v_flex,
};
use engine::{Error, MAX_PATTERN, Operation, Options, Outcome, WordRules};
use gpui_kit::prelude::FluentBuilder;
pub(super) use history::FindHistory;
use history::{Field, Selection};
pub(crate) use keys::{Commands, guard_preedit};
use std::{
    ops::Range,
    sync::atomic::{AtomicBool, Ordering},
};

gpui_kit::actions!(
    runepad,
    [
        RegexFind,
        SelectMatches,
        GoToLine,
        QueryHistory,
        InsertFindTab
    ]
);

pub(super) fn bind(cx: &mut App) {
    let mac = cfg!(target_os = "macos");
    cx.bind_keys([
        KeyBinding::new("escape", input::Escape, Some("RunepadSearch")),
        KeyBinding::new("alt-down", QueryHistory, Some("RunepadSearch > Input")),
        KeyBinding::new(
            if mac {
                "cmd-shift-space"
            } else {
                "ctrl-shift-space"
            },
            InsertFindTab,
            Some("RunepadSearch > Input"),
        ),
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
    query: Entity<TextareaState>,
    replacement: Entity<TextareaState>,
    history: Option<Selection>,
    line: Option<Entity<InputState>>,
    options: Options,
    // Keep the original bounds separate from the editor selection: navigating
    // a result replaces the latter. An expired scope must never mean "all".
    scope: Option<Scope>,
    open: bool,
    replace_open: bool,
    request: u64,
    running: Option<Command>,
    preview: preview::Preview,
    _events: [Subscription; 4],
}

// Cancelling a foreground task alone cannot interrupt synchronous matching
// that is already running on a worker. Both previews and commands own a guard.
#[derive(Default)]
struct CancelOnDrop(Arc<AtomicBool>);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

struct Command {
    query: SharedString,
    replacement: SharedString,
    revision: u64,
    location: Option<u64>,
    selections: Vec<(Range<usize>, bool)>,
    _stop: CancelOnDrop,
}

struct Scope {
    span: Range<usize>,
    revision: u64,
}

impl Panel {
    pub(super) fn has_focus(&self, w: &Window, cx: &App) -> bool {
        self.open && self.focus.contains_focused(w, cx)
    }

    #[cfg(all(test, feature = "ui-tests"))]
    pub(crate) fn query_input(&self) -> Entity<TextareaState> {
        self.query.clone()
    }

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

    pub(super) fn needs_refresh(&self) -> bool {
        self.open || self.running.is_some()
    }

    pub(super) fn showing_search(&self, replace: bool) -> bool {
        self.open && self.line.is_none() && self.replace_open == replace
    }

    pub(super) fn deactivate(&mut self, cx: &mut Cx) {
        self.history = None;
        self.cancel();
        self.preview.reset(cx);
    }

    fn cancel(&mut self) {
        self.request += 1;
        self.running = None;
    }

    fn set_scope(&mut self, scope: Option<Scope>, cx: &mut Cx) {
        self.cancel();
        self.preview
            .frame(scope.as_ref().map(|s| s.span.clone()), cx);
        self.scope = scope;
    }

    fn expired(&self, revision: u64, text: &Rope) -> bool {
        // The editor can notify before the tab receives its Change event.
        self.scope.as_ref().is_some_and(|s| {
            s.revision != revision
                || s.span.is_empty()
                || s.span.end > text.len()
                || !text.is_char_boundary(s.span.start)
                || !text.is_char_boundary(s.span.end)
        })
    }

    fn span(&self, len: usize) -> Range<usize> {
        self.scope.as_ref().map_or(0..len, |s| s.span.clone())
    }

    fn sync_words(&mut self, words: WordRules, cx: &mut Cx) {
        if self.options.word && self.options.words != words {
            self.options.words = words;
            self.cancel();
            self.preview.reset(cx);
        }
    }
}

impl Workspace {
    fn panel(&mut self, w: &mut Window, cx: &mut Cx) -> &mut Panel {
        let tab = &mut self.tabs[self.layout.active];
        let id = tab.id;
        tab.search.get_or_insert_with(|| {
            let query = history::field(w, cx);
            let replacement = history::field(w, cx);
            let mut watch = |input: &Entity<TextareaState>, field| {
                cx.subscribe(input, move |s, _, event: &InputEvent, cx| {
                    let Some(panel) = s
                        .tabs
                        .get_mut(s.layout.active)
                        .filter(|t| t.id == id)
                        .and_then(|t| t.search.as_mut())
                    else {
                        return;
                    };
                    if matches!(event, InputEvent::Change) {
                        if field == Field::Replacement
                            && panel.running.as_ref().is_some_and(|job| {
                                job.replacement != panel.replacement.read(cx).value()
                            })
                        {
                            panel.cancel();
                            cx.notify();
                        }
                        s.dismiss_history(cx);
                        if field == Field::Query {
                            s.highlight(cx);
                        }
                    } else if matches!(event, InputEvent::Focus)
                        && panel.history.as_ref().is_some_and(|h| h.field != field)
                    {
                        s.dismiss_history(cx);
                    }
                })
            };
            let changed = watch(&query, Field::Query);
            let replacement_changed = watch(&replacement, Field::Replacement);
            // Marking and clearing a preedit can both happen without Change.
            // Suspend old matches while the IME owns a field and resume even
            // when cancelling leaves the committed query unchanged.
            let mut observe_preedit = |field: &Entity<TextareaState>| {
                let mut preediting = false;
                cx.observe(field, move |s, field, cx| {
                    let composing = field.read(cx).is_composing();
                    if std::mem::replace(&mut preediting, composing) == composing {
                        return;
                    }
                    if let Some(panel) = s
                        .tabs
                        .get_mut(s.layout.active)
                        .filter(|t| t.id == id)
                        .and_then(|t| t.search.as_mut())
                        .filter(|p| p.open)
                    {
                        if composing {
                            panel.history = None;
                            panel.cancel();
                        }
                        s.refresh_preview(cx);
                        cx.notify();
                    }
                })
            };
            let events = [
                changed,
                replacement_changed,
                observe_preedit(&query),
                observe_preedit(&replacement),
            ];
            Panel {
                preview: preview::Preview::new(&tab.editor, cx),
                focus: cx.focus_handle(),
                query,
                replacement,
                history: None,
                options: Options::default(),
                scope: None,
                line: None,
                open: false,
                replace_open: false,
                request: 0,
                running: None,
                _events: events,
            }
        })
    }

    fn toggle_search_scope(&mut self, cx: &mut Cx) {
        if self.composing(cx) {
            return;
        }
        let tab = &mut self.tabs[self.layout.active];
        let Some(panel) = tab.search.as_mut().filter(|p| p.open && p.line.is_none()) else {
            return;
        };
        let scope = if panel.scope.is_some() {
            None
        } else {
            let state = tab.editor.read(cx);
            let span = state.selected_range();
            if span.is_empty() || state.selections().len() != 1 {
                return self.warn(
                    self.tr(
                        "请先在正文中选中一段连续文字。",
                        "Select one continuous range in the editor first.",
                    )
                    .into(),
                    cx,
                );
            }
            Some(Scope {
                span,
                revision: tab.revision,
            })
        };
        panel.set_scope(scope, cx);
        self.highlight(cx);
    }

    fn highlight(&mut self, cx: &mut Cx) {
        let tab = &mut self.tabs[self.layout.active];
        let Some(panel) = tab.search.as_mut() else {
            return;
        };
        // Change may be delivered after a button click in the same frame.
        // Only invalidate a job that actually read a different query.
        if panel
            .running
            .as_ref()
            .is_some_and(|job| job.query != panel.query.read(cx).value())
        {
            panel.cancel();
        }
        panel.preview.reset(cx);
        tab.editor.update(cx, |s, cx| {
            s.set_selection_focus(panel.open.then(|| panel.focus.clone()), cx);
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
        self.cancel_location_request();
        let tab = &self.tabs[self.layout.active];
        let current = tab.search.as_ref().filter(|p| p.open && p.line.is_none());
        if toggle && current.is_some_and(|p| p.showing_search(replace)) {
            return self.hide_search(w, cx);
        }
        // Switching modes must not replace the query with the current match,
        // which may differ in spelling or be the result of a regex search.
        let state = tab.editor.read(cx);
        let opening = current.is_none();
        let seed =
            (opening && !state.selected_range().is_empty() && state.selected_range().len() <= 400)
                .then(|| state.selected_text().to_string())
                .filter(|s| s.encode_utf16().count() <= 100);
        let p = self.panel(w, cx);
        p.cancel();
        p.open = true;
        p.history = None;
        p.replace_open = replace || regex;
        p.line = None;
        if regex {
            p.options.regex = true;
        }
        if let Some(seed) = seed {
            let value = if p.options.regex {
                regex::escape(&seed)
            } else if seed.contains(['\n', '\r', '\t']) {
                seed
            } else {
                seed.replace('\\', "\\\\")
            };
            p.query.update(cx, |s, cx| s.set_value(value, w, cx));
        }
        let field = if replace { &p.replacement } else { &p.query };
        field.update(cx, |s, cx| {
            s.focus_handle(cx).focus(w, cx);
            s.select_all(w, cx);
        });
        if opening || regex {
            self.highlight(cx);
        } else {
            cx.notify();
        }
    }

    pub(super) fn go_to_line(&mut self, w: &mut Window, cx: &mut Cx) {
        if self.composing(cx) {
            return;
        }
        self.cancel_location_request();
        let state = self.tabs[self.layout.active].editor.read(cx);
        let row = state.text().offset_to_point(state.cursor()).row + 1;
        let input = cx.new(|cx| InputState::new(w, cx).default_value(row.to_string()));
        input.update(cx, |s, cx| {
            s.focus_handle(cx).focus(w, cx);
            s.select_all(w, cx);
        });
        let panel = self.panel(w, cx);
        panel.set_scope(None, cx);
        panel.history = None;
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
            p.history = None;
            p.preview.reset(cx);
            p.line = None;
            p.set_scope(None, cx);
        }
        tab.editor.update(cx, |s, cx| {
            s.set_selection_focus(None, cx);
            s.close_search(cx);
            // A pending Select All Matches can finish while the user is
            // filtering tabs. Its completion must never divert typing.
            if self.navigator.is_none() && !self.explore.visible() {
                s.focus_handle(cx).focus(w, cx);
            }
        });
        cx.notify();
    }

    fn search_action(&mut self, op: Operation, w: &mut Window, cx: &mut Cx) {
        if self.composing(cx) {
            return;
        }
        let tab = &mut self.tabs[self.layout.active];
        let words = WordRules::for_language(tab.syntax());
        let Some(panel) = tab
            .search
            .as_mut()
            .filter(|p| !p.query.read(cx).value().is_empty())
        else {
            // An empty query needs input, not a change of mode. In particular,
            // pressing Enter in Replace must leave the typed replacement visible.
            if let Some(p) = tab.search.as_ref().filter(|p| p.open && p.line.is_none()) {
                p.query.focus_handle(cx).focus(w, cx);
                return;
            }
            return self.find(false, false, false, w, cx);
        };
        panel.sync_words(words, cx);
        // An obsolete F3 must not block a newer command. Leave active
        // replacements and repeated keys on the same request alone.
        if panel
            .running
            .as_ref()
            .and_then(|job| job.location)
            .is_some_and(|n| n != self.explore.location_request)
        {
            panel.cancel();
        }
        if panel.running.is_some() || panel.line.is_some() {
            return;
        }
        if panel.expired(tab.revision, tab.editor.read(cx).text()) {
            return self.warn(
                self.tr(
                    "查找范围已失效。请关闭「选区内」或重新选中文字后再次启用。",
                    "Search range expired. Turn off Selection, or select text and enable it again.",
                )
                .into(),
                cx,
            );
        }
        let query = panel.query.read(cx).value();
        let replacement = panel.replacement.read(cx).value();
        let options = panel.options;
        let token = panel.request;
        let (id, rev) = (tab.id, tab.revision);
        let editor = tab.editor.read(cx);
        let rope = editor.text().clone();
        let old_len = rope.len();
        let span = panel.span(old_len);
        let work_span = span.clone();
        let selections = editor.selections();
        let mut mapped = selections.clone();
        let marks = if op == Operation::ReplaceAll {
            tab.tools.bookmark_rows()
        } else {
            Vec::new()
        };
        panel.history = None;
        let stop = CancelOnDrop::default();
        let stopped = stop.0.clone();
        // F3 can navigate with the bar closed, without moving focus or
        // changing the selection. Only supersede a jump once work starts.
        let location = self.explore.next_location_request();
        panel.running = Some(Command {
            query: query.clone(),
            replacement: replacement.clone(),
            revision: rev,
            location: matches!(op, Operation::Next | Operation::Prev).then_some(location),
            selections,
            _stop: stop,
        });
        cx.notify();
        let work = cx.background_spawn(async move {
            // Map sparse line starts alongside the selection endpoints. Keep
            // them out of the editor's real selection list and its limits.
            let mut anchors = marks
                .iter()
                .map(|&row| {
                    let at = rope.line_start_offset(row);
                    (at..at, false)
                })
                .collect::<Vec<_>>();
            let result = engine::run_mapped(
                &engine::Source::slice(&rope, work_span)
                    .with_cancel(&|| stopped.load(Ordering::Relaxed)),
                &query,
                &replacement,
                &mut mapped,
                &mut anchors,
                op,
                options,
            );
            (result, mapped, marks, anchors)
        });
        cx.spawn_in(w, async move |weak, cx| {
            let (result, mapped, marks, anchors) = work.await;
            let _ = weak.update_in(cx, |s, w, cx| {
                let Some(tab) = s.tabs.iter_mut().find(|t| t.id == id) else {
                    return;
                };
                let words = WordRules::for_language(tab.syntax());
                let Some(panel) = tab.search.as_mut().filter(|p| p.request == token) else {
                    return;
                };
                let Some(job) = panel.running.take() else {
                    return;
                };
                cx.notify();
                if job
                    .location
                    .is_some_and(|n| n != s.explore.location_request)
                    || panel.query.read(cx).value() != job.query
                    || panel.replacement.read(cx).value() != job.replacement
                    || panel.options != options
                    || (options.word && options.words != words)
                    || tab.revision != rev
                    || tab.editor.read(cx).text().len() != old_len
                    || tab.editor.read(cx).selections() != job.selections
                {
                    return;
                }
                let editor = tab.editor.clone();
                if s.tabs[s.layout.active].id != id || s.composing(cx) {
                    return;
                }
                s.notice = None;
                // A preview, partial IME input or an obsolete request must
                // never end up in the history of explicitly submitted terms.
                if result.is_ok() {
                    s.find_history.remember(Field::Query, job.query);
                    if matches!(op, Operation::Replace | Operation::ReplaceAll) {
                        s.find_history.remember(Field::Replacement, job.replacement);
                    }
                }
                let replacing = matches!(
                    &result,
                    Ok(Some(Outcome::Replace(..) | Outcome::ReplaceAll(..)))
                );
                match result {
                    Err(e) => {
                        let msg = match e {
                            Error::Cancelled => return,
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
                    Ok(Some(Outcome::Replace(range, text))) => editor.update(cx, |state, cx| {
                        let inserted = range.start..range.start + text.len();
                        state.set_selected_range(range, cx);
                        state.replace(text, w, cx);
                        state.set_selected_range(inserted, cx);
                    }),
                    Ok(Some(Outcome::ReplaceAll(text, count))) => {
                        editor.update(cx, |state, cx| {
                            let offset = state.scroll_offset();
                            let y = state.scroll_y_f64();
                            let len = text.len();
                            if span.len() == old_len {
                                state.replace_all(text, w, cx);
                            } else {
                                state.set_selected_range(span.clone(), cx);
                                state.replace(text, w, cx);
                            }
                            let rope = state.text();
                            let rows = marks
                                .into_iter()
                                .zip(anchors)
                                .map(|(row, (range, _))| {
                                    (row, rope.offset_to_point(range.start.min(rope.len())).row)
                                })
                                .collect();
                            s.tabs[s.layout.active]
                                .tools
                                .map_bookmarks(span.clone(), len, rows);
                            state.set_selections(mapped, cx);
                            state.set_scroll_offset(offset, cx);
                            state.set_scroll_y_f64(y, cx);
                        });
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
                // The edit's Change notification advances the tab revision
                // once. Keep both the unchanged prefix and suffix outside.
                if replacing
                    && let Some(panel) = s.tabs[s.layout.active].search.as_mut()
                    && panel.scope.is_some()
                {
                    let end = editor.read(cx).text().len() - (old_len - span.end);
                    panel.set_scope(
                        Some(Scope {
                            span: span.start..end,
                            revision: rev + 1,
                        }),
                        cx,
                    );
                }
            });
        })
        .detach();
    }

    pub(super) fn search_keys(&self, root: Stateful<Div>, cx: &mut Cx) -> Stateful<Div> {
        let root = keys::actions(root, cx)
            .capture_action(
                cx.listener(|s, _: &input::Undo, w, cx| s.bookmark_replay(Some(true), w, cx)),
            )
            .capture_action(
                cx.listener(|s, _: &input::Redo, w, cx| s.bookmark_replay(Some(false), w, cx)),
            )
            // With no history to replay Kit bubbles the action and emits no edit.
            .on_action(cx.listener(|s, _: &input::Undo, w, cx| {
                s.bookmark_replay(None, w, cx);
                cx.propagate();
            }))
            .on_action(cx.listener(|s, _: &input::Redo, w, cx| {
                s.bookmark_replay(None, w, cx);
                cx.propagate();
            }))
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
                    if !s.dismiss_history(cx) {
                        s.hide_search(w, cx);
                    }
                }
            }))
        } else {
            root.on_action(cx.listener(|s, _: &input::Escape, w, cx| {
                let editor = &s.tabs[s.layout.active].editor;
                let state = editor.read(cx);
                if editor.focus_handle(cx).is_focused(w)
                    && !s.composing(cx)
                    && !state.selected_range().is_empty()
                {
                    editor.update(cx, |s, cx| s.unselect(w, cx));
                } else {
                    cx.propagate();
                }
            }))
        }
    }

    fn cycle_search(&mut self, backwards: bool, w: &mut Window, cx: &mut Cx) {
        if self.composing(cx) {
            return;
        }
        self.dismiss_history(cx);
        if let Some(p) = &mut self.tabs[self.layout.active].search
            && !p.replace_open
            && p.query.focus_handle(cx).is_focused(w)
        {
            // The replacement input is not in the current frame's tab order yet.
            p.replace_open = true;
            p.replacement.focus_handle(cx).focus(w, cx);
            cx.notify();
        } else if backwards {
            w.focus_prev(cx);
        } else {
            w.focus_next(cx);
        }
    }

    pub(super) fn search_bar(&self, panel: &Panel, width: Pixels, cx: &mut Cx) -> impl IntoElement {
        let palette = ui::Palette::new(cx);
        let compact = width < px(610.);
        let close = ui::tool("rx-close", "x", self.tr("关闭  Esc", "Close  Esc"))
            .tab_index(3)
            .on_click(cx.listener(|s, _, w, cx| s.hide_search(w, cx)));
        let field = |id: &'static str, field: &Entity<InputState>, label: &'static str, icon| {
            div().flex_1().min_w_0().child(
                Input::new(field)
                    .id(id)
                    .small()
                    .aria_label(label)
                    .when(compact, |el| {
                        el.prefix(ui::icon(icon).text_color(palette.sub))
                    }),
            )
        };
        let bar = v_flex()
            .track_focus(&panel.focus)
            .id("find-panel")
            .key_context("RunepadSearch")
            // Keep the fields together across the two rows. Toggles and
            // actions follow them in both the wide and compact layouts.
            .tab_group()
            .flex_shrink_0()
            .px_2()
            .py_1p5()
            .gap_1p5()
            .bg(palette.chrome)
            .text_size(px(13.))
            .border_b_1()
            .border_color(palette.rule)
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
                if action.secondary {
                    return s.insert_find_character("\n", w, cx);
                }
                if let Some(h) = &p.history {
                    return s.choose_history(h.index, false, w, cx);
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
            let lines = self.tabs[self.layout.active]
                .editor
                .read(cx)
                .text()
                .lines_len();
            let help = self.tr(
                "行号、相对行或百分比，例如 42、+3、50%。冒号后是从 0 开始的 UTF-16 列。",
                "Line, offset or percentage, e.g. 42, +3 or 50%. After a colon, use a zero-based UTF-16 column.",
            );
            return bar.child(
                h_flex()
                    .gap_2()
                    .when(!compact, |el| el.child(label))
                    .child(field("goto-line", line, label, "hash"))
                    .when(!compact, |row| {
                        row.child(
                            div()
                                .id("line-count")
                                .tooltip(move |w, cx| {
                                    component::tooltip::Tooltip::new(help).build(w, cx)
                                })
                                .text_color(palette.sub)
                                .text_size(px(12.))
                                .child(format!("1 – {lines}")),
                        )
                    })
                    .child(
                        Button::new("go")
                            .tab_index(1)
                            .small()
                            .primary()
                            .label(self.tr("跳转", "Go"))
                            .on_click(cx.listener(|s, _, w, cx| s.jump(w, cx))),
                    )
                    .child(close),
            );
        }

        let action = |id, icon, hint, op| {
            ui::tool(id, icon, hint)
                .tab_index(2)
                .on_click(cx.listener(move |s, _, w, cx| s.search_action(op, w, cx)))
        };
        let option_button =
            |id: &'static str, label: &'static str, hint: &'static str, selected| {
                Button::new(id)
                    .tab_index(1)
                    .small()
                    .compact()
                    .ghost()
                    .label(label)
                    .accessibility_label(hint)
                    .selected(selected)
                    .toggled(selected)
                    .when(selected, |el| {
                        el.bg(palette.selected).text_color(palette.accent)
                    })
                    .tooltip(hint)
            };
        let toggle = |id, label, hint, option: fn(&mut Options) -> &mut bool| {
            let mut options = panel.options;
            let selected = *option(&mut options);
            option_button(id, label, hint, selected).on_click(cx.listener(move |s, _, _, cx| {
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
        let tab = &self.tabs[self.layout.active];
        let state = tab.editor.read(cx);
        let label = if panel.expired(tab.revision, state.text()) {
            self.tr("范围失效", "Range expired").to_owned()
        } else if panel.running.is_some() {
            "…".to_owned()
        } else {
            panel.preview.label(state.selected_range(), self)
        };
        let expanded = panel.replace_open;
        let disclosure = ui::tool(
            "rx-disclosure",
            if expanded {
                "chevron-down"
            } else {
                "chevron-right"
            },
            if expanded {
                self.tr("收起替换", "Hide Replace")
            } else {
                self.tr("展开替换", "Show Replace")
            },
        )
        .aria_expanded(expanded)
        .on_click(cx.listener(move |s, _, w, cx| s.find(!expanded, false, false, w, cx)));

        // Keep the input, result navigation and close button in view while
        // resizing the explorer. Only the options move to a second row.
        let options = || {
            h_flex()
                .gap_1()
                .flex_1()
                .min_w_0()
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
                .child(
                    option_button(
                        "rx-scope",
                        self.tr("选区内", "Selection"),
                        self.tr("仅在选区内查找和替换", "Find and Replace in Selection"),
                        panel.scope.is_some(),
                    )
                    .on_click(cx.listener(|s, _, _, cx| s.toggle_search_scope(cx))),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(12.))
                        .text_color(palette.accent)
                        .text_center()
                        .child(label.clone()),
                )
                .child(action(
                    "rx-select",
                    "list-checks",
                    self.tr("全选匹配", "Select All Matches"),
                    Operation::Select,
                ))
        };
        let caption = |label: &'static str| div().w(px(54.)).text_color(palette.sub).child(label);
        let actions = || {
            h_flex()
                .gap_1()
                .flex_shrink_0()
                .when(!compact, |el| el.w(px(386.)))
        };
        let find = self.tr("查找", "Find");
        let replace = self.tr("替换", "Replace");
        bar.on_mouse_down_out(cx.listener(|s, _, _, cx| {
            s.dismiss_history(cx);
        }))
        .capture_action(cx.listener(|s, _: &QueryHistory, w, cx| {
            cx.stop_propagation();
            if let Some(field) = s.focused_find_field(w, cx) {
                s.toggle_history(field, w, cx);
            }
        }))
        .capture_action(cx.listener(|s, _: &InsertFindTab, w, cx| {
            cx.stop_propagation();
            s.insert_find_character("\t", w, cx);
        }))
        .capture_action(cx.listener(|s, _: &input::MoveUp, w, cx| {
            s.move_history(false, w, cx);
        }))
        .capture_action(cx.listener(|s, _: &input::MoveDown, w, cx| {
            s.move_history(true, w, cx);
        }))
        .capture_action(cx.listener(|s, _: &input::Delete, w, cx| {
            if let Some(h) = s.tabs[s.layout.active]
                .search
                .as_ref()
                .and_then(|p| p.history.as_ref())
            {
                cx.stop_propagation();
                s.choose_history(h.index, true, w, cx);
            }
        }))
        .capture_action(cx.listener(|s, _: &input::IndentInline, w, cx| {
            cx.stop_propagation();
            s.cycle_search(false, w, cx);
        }))
        .capture_action(cx.listener(|s, _: &input::OutdentInline, w, cx| {
            cx.stop_propagation();
            s.cycle_search(true, w, cx);
        }))
        .child(
            h_flex()
                .gap_1()
                .child(disclosure)
                .when(!compact, |el| el.child(caption(find)))
                .child(self.find_field(panel, Field::Query, compact, cx))
                .child(
                    actions()
                        .when(!compact, |el| el.child(options()))
                        .child(action(
                            "rx-prev",
                            "arrow-up",
                            self.tr("上一个  Shift+F3", "Previous  Shift+F3"),
                            Operation::Prev,
                        ))
                        .child(action(
                            "rx-next",
                            "arrow-down",
                            self.tr("下一个  F3", "Next  F3"),
                            Operation::Next,
                        ))
                        .child(close),
                ),
        )
        .when(compact, |el| el.child(h_flex().child(options())))
        .when(expanded, |el| {
            let selected = self.tr("替换选中", "Replace Selected");
            let all = self.tr("全部替换", "Replace All");
            el.child(
                h_flex()
                    .gap_1()
                    .pl_7()
                    .when(!compact, |el| el.child(caption(replace)))
                    .child(self.find_field(panel, Field::Replacement, compact, cx))
                    .child(
                        actions()
                            .child(
                                action("rx-replace", "replace", selected, Operation::Replace)
                                    .when(!compact, |el| el.label(selected).outline()),
                            )
                            .child(
                                action("rx-all", "replace-all", all, Operation::ReplaceAll)
                                    .when(!compact, |el| el.label(all).outline()),
                            ),
                    ),
            )
        })
        .when_some(panel.history.as_ref(), |bar, selected| {
            bar.child(self.history_view(selected, cx))
        })
    }
}

fn line_offset(text: &Rope, cursor: usize, input: &str) -> Option<usize> {
    let input = input.trim();
    let percent = input.ends_with('%');
    let input = input.strip_suffix('%').unwrap_or(input);
    let (number, column) = match input.split_once([':', '：']) {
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

    #[cfg(feature = "ui-tests")]
    #[gpui_kit::test]
    fn last_navigation_wins_between_hidden_find_and_quick_open(cx: &mut gpui_kit::TestAppContext) {
        use super::Operation;
        use crate::ui_tests::Fixture;
        use gpui_kit::AppContext;
        let app = Fixture::new(cx, "one two");
        let path = app._home.path().canonicalize().unwrap().join("target.txt");
        std::fs::write(&path, "opened").unwrap();
        cx.update_window(app.window.into(), |_, w, cx| {
            app.view.update(cx, |s, cx| {
                s.tabs[0]
                    .editor
                    .update(cx, |e, cx| e.set_selected_range(0..3, cx));
                s.find(false, false, false, w, cx);
                s.hide_search(w, cx);
                s.open_quick_path(path.clone(), None, w, cx);
                // The only match wraps back to exactly the same selection.
                s.search_action(Operation::Next, w, cx);
                s.search_action(Operation::Next, w, cx);
            });
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(app.text(cx), "one two");
        assert_eq!(app.selections(cx), vec![0..3]);
        cx.update_window(app.window.into(), |_, w, cx| {
            app.view.update(cx, |s, cx| {
                s.tabs[0]
                    .editor
                    .update(cx, |e, cx| e.set_selected_range(4..4, cx));
                s.search_action(Operation::Prev, w, cx);
                s.open_quick_path(path.clone(), None, w, cx);
                s.search_action(Operation::Next, w, cx);
            });
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(app.text(cx), "one two");
        assert_eq!(app.selections(cx), vec![0..3]);
        cx.update_window(app.window.into(), |_, w, cx| {
            app.view.update(cx, |s, cx| {
                s.tabs[0]
                    .editor
                    .update(cx, |e, cx| e.set_selected_range(4..4, cx));
                s.search_action(Operation::Prev, w, cx);
                s.file_action = true;
                s.open_quick_path(path, None, w, cx);
            });
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(app.selections(cx), vec![4..4]);
        cx.update(|cx| app.view.update(cx, |s, _| s.file_action = false));
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(200));
        cx.run_until_parked();
        assert_eq!(app.text(cx), "opened");
    }

    #[cfg(feature = "ui-tests")]
    #[gpui_kit::test]
    fn closing_search_and_moving_a_hidden_search_cursor_signal_workers(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use super::{Operation, Ordering, Workspace};
        use crate::ui_tests::Fixture;
        use gpui_kit::AppContext;
        let app = Fixture::new(cx, "a a a");
        app.shortcut(cx, "f");
        app.input(cx, "a");
        app.key(cx, "tab");
        app.input(cx, "b");
        cx.update_window(app.window.into(), |_, w, cx| {
            app.view.update(cx, |s, cx| {
                let token = |s: &Workspace| {
                    s.tabs[0]
                        .search
                        .as_ref()
                        .unwrap()
                        .running
                        .as_ref()
                        .unwrap()
                        ._stop
                        .0
                        .clone()
                };
                s.search_action(Operation::ReplaceAll, w, cx);
                let first = token(s);
                s.hide_search(w, cx);
                assert!(first.load(Ordering::Relaxed));
                s.search_action(Operation::Next, w, cx);
                let next = token(s);
                s.tabs[0]
                    .editor
                    .update(cx, |state, cx| state.set_selected_range(1..3, cx));
                s.refresh_preview(cx);
                assert!(next.load(Ordering::Relaxed));
            });
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(app.text(cx), "a a a");
        assert_eq!(app.selections(cx), vec![1..3]);
    }

    #[test]
    fn jump_relative_percent_and_utf16() {
        assert_eq!(
            line_offset(&Rope::from("中🙂文"), 0, "1：3"),
            Some("中🙂".len())
        );
        let text = Rope::from("a\nb\n中🙂文\nd");
        assert_eq!(line_offset(&text, 2, "+1:3"), Some(11));
        assert_eq!(line_offset(&text, 4, "-2"), Some(0));
        assert_eq!(line_offset(&text, 1, "50%"), Some(2));
        assert_eq!(line_offset(&text, 4, "9999:99"), Some(text.len()));
        assert_eq!(line_offset(&text, 0, "??"), None);
    }
}
