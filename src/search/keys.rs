//! CodeMirror commands not already provided by Kit. Bind them only inside
//! the editor so a shortcut cannot edit a document from a panel's text box.
mod comments;
mod edits;
mod indentation;
mod javascript;
mod markdown;
mod navigation;
mod syntax;
use super::*;
use std::{collections::VecDeque, ops::Range};
use syntax::{Navigation, Structure};

gpui_kit::actions!(
    runepad,
    [
        SelectNext,
        SelectOccurrences,
        Fold,
        Unfold,
        FoldAll,
        UnfoldAll,
        MoveLineUp,
        MoveLineDown,
        CopyLineUp,
        CopyLineDown,
        SelectLine,
        DeleteLine,
        BlankLine,
        BlockComment,
        MatchingBracket,
        ParentSyntax,
        UndoSelection,
        RedoSelection,
        ToggleTabFocus,
        Reindent,
        SyntaxLeft,
        SyntaxRight,
        ExtendLeft,
        ExtendRight,
        SelectPageUp,
        SelectPageDown,
        SplitLine,
        Transpose,
    ]
);

pub(super) fn bind(cx: &mut App) {
    javascript::configure(cx);
    let scope = Some("RunepadBody > Input");
    let mac = cfg!(target_os = "macos");
    if mac {
        use gpui_kit::base::actions::{SelectDown, SelectLeft, SelectRight, SelectUp};
        cx.bind_keys([
            KeyBinding::new("ctrl-p", input::MoveUp, scope),
            KeyBinding::new("ctrl-n", input::MoveDown, scope),
            KeyBinding::new("ctrl-shift-p", SelectUp, scope),
            KeyBinding::new("ctrl-shift-n", SelectDown, scope),
            KeyBinding::new("ctrl-shift-b", SelectLeft, scope),
            KeyBinding::new("ctrl-shift-f", SelectRight, scope),
            KeyBinding::new("ctrl-d", input::Delete, scope),
            KeyBinding::new("ctrl-alt-h", input::DeleteToPreviousWordStart, scope),
            KeyBinding::new("ctrl-o", SplitLine, scope),
            KeyBinding::new("ctrl-t", Transpose, scope),
            KeyBinding::new("ctrl-v", input::MovePageDown, scope),
            KeyBinding::new("ctrl-up", input::MovePageUp, scope),
            KeyBinding::new("ctrl-down", input::MovePageDown, scope),
            KeyBinding::new("ctrl-shift-up", SelectPageUp, scope),
            KeyBinding::new("ctrl-shift-down", SelectPageDown, scope),
            KeyBinding::new("cmd-home", input::MoveToStart, scope),
            KeyBinding::new("cmd-end", input::MoveToEnd, scope),
            KeyBinding::new("cmd-shift-home", input::SelectToStart, scope),
            KeyBinding::new("cmd-shift-end", input::SelectToEnd, scope),
        ]);
    }
    if cfg!(target_os = "linux") {
        // Kit's Linux shortcut overlaps CopyLine. Preserve the old editor
        // binding when the desktop passes Ctrl+Alt+Arrow to the application.
        use gpui_kit::base::input::{AddCursorAbove, AddCursorBelow};
        cx.bind_keys([
            KeyBinding::new("ctrl-alt-up", AddCursorAbove, scope),
            KeyBinding::new("ctrl-alt-down", AddCursorBelow, scope),
        ]);
    }
    cx.bind_keys([
        KeyBinding::new("shift-pageup", SelectPageUp, scope),
        KeyBinding::new("shift-pagedown", SelectPageDown, scope),
        KeyBinding::new(if mac { "cmd-d" } else { "ctrl-d" }, SelectNext, scope),
        KeyBinding::new(
            if mac { "cmd-shift-l" } else { "ctrl-shift-l" },
            SelectOccurrences,
            scope,
        ),
        KeyBinding::new(if mac { "cmd-alt-[" } else { "ctrl-shift-[" }, Fold, scope),
        KeyBinding::new(
            if mac { "cmd-alt-]" } else { "ctrl-shift-]" },
            Unfold,
            scope,
        ),
        KeyBinding::new("ctrl-alt-[", FoldAll, scope),
        KeyBinding::new("ctrl-alt-]", UnfoldAll, scope),
        KeyBinding::new("alt-up", MoveLineUp, scope),
        KeyBinding::new("alt-down", MoveLineDown, scope),
        KeyBinding::new("alt-shift-up", CopyLineUp, scope),
        KeyBinding::new("alt-shift-down", CopyLineDown, scope),
        KeyBinding::new(if mac { "ctrl-l" } else { "alt-l" }, SelectLine, scope),
        KeyBinding::new(
            if mac { "cmd-shift-k" } else { "ctrl-shift-k" },
            DeleteLine,
            scope,
        ),
        KeyBinding::new(
            if mac { "cmd-enter" } else { "ctrl-enter" },
            BlankLine,
            scope,
        ),
        KeyBinding::new("alt-shift-a", BlockComment, scope),
        KeyBinding::new(
            if mac { "cmd-shift-\\" } else { "ctrl-shift-\\" },
            MatchingBracket,
            scope,
        ),
        KeyBinding::new(if mac { "cmd-i" } else { "ctrl-i" }, ParentSyntax, scope),
        KeyBinding::new("ctrl-shift-z", input::Redo, scope),
        KeyBinding::new(if mac { "cmd-u" } else { "ctrl-u" }, UndoSelection, scope),
        KeyBinding::new(
            if mac { "cmd-shift-u" } else { "alt-u" },
            RedoSelection,
            scope,
        ),
        KeyBinding::new(
            if mac { "alt-shift-m" } else { "ctrl-m" },
            ToggleTabFocus,
            scope,
        ),
        KeyBinding::new(
            if mac { "cmd-alt-\\" } else { "ctrl-alt-\\" },
            Reindent,
            scope,
        ),
        KeyBinding::new(
            if mac { "ctrl-left" } else { "alt-left" },
            SyntaxLeft,
            scope,
        ),
        KeyBinding::new(
            if mac { "ctrl-right" } else { "alt-right" },
            SyntaxRight,
            scope,
        ),
        KeyBinding::new(
            if mac {
                "ctrl-shift-left"
            } else {
                "alt-shift-left"
            },
            ExtendLeft,
            scope,
        ),
        KeyBinding::new(
            if mac {
                "ctrl-shift-right"
            } else {
                "alt-shift-right"
            },
            ExtendRight,
            scope,
        ),
    ]);
}

pub(crate) fn guard_preedit(root: Stateful<Div>, cx: &mut Cx) -> Stateful<Div> {
    // An IME owns its marked range until the platform commits or cancels it.
    // Kit dispatches bound actions before KeyDown listeners. Returning from a
    // Markdown/search shortcut alone would let Enter overwrite the mark with a
    // newline, Escape commit the unfinished spelling, or Undo replay it.
    macro_rules! guard_preedit {
        ($($action:ident),+ $(,)?) => {
            root$(.capture_action(cx.listener(|s, _: &input::$action, _, cx| {
                if s.composing(cx) {
                    cx.stop_propagation();
                }
            })))+
        };
    }
    let root = guard_preedit!(
        Enter,
        Escape,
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
        OutdentInline,
    );
    root.capture_any_mouse_down(cx.listener(|s, _, w, cx| {
        // Avoid transferring an outstanding composition to another text field.
        if s.composing(cx) {
            w.prevent_default();
        }
    }))
    .capture_key_down(cx.listener(|s, event: &KeyDownEvent, _, cx| {
        let key = &event.keystroke;
        // A raw candidate key may reach the editor in addition to the
        // platform's composition callbacks. Do not insert it as fallback
        // text. Native character input and committed text still go through.
        if !event.prefer_character_input
            && key.modifiers == Modifiers::default()
            && (key.key == "space" || matches!(key.key.as_bytes(), [b'0'..=b'9']))
            && s.composing(cx)
        {
            cx.stop_propagation();
        }
    }))
}

pub(super) fn actions(root: Stateful<Div>, cx: &mut Cx) -> Stateful<Div> {
    macro_rules! line {
        ($action:ty, $command:ident) => {
            cx.listener(|s, _: &$action, w, cx| s.lines(Line::$command, w, cx))
        };
    }
    guard_preedit(root, cx)
        .capture_key_down(cx.listener(|s, event: &KeyDownEvent, w, cx| s.jsx_typed(event, w, cx)))
        .on_action(cx.listener(|s, _: &SelectNext, _, cx| s.occurrences(false, cx)))
        .on_action(cx.listener(|s, _: &SelectOccurrences, _, cx| s.occurrences(true, cx)))
        .on_action(cx.listener(|s, _: &Fold, _, cx| s.fold(true, false, cx)))
        .on_action(cx.listener(|s, _: &Unfold, _, cx| s.fold(false, false, cx)))
        .on_action(cx.listener(|s, _: &FoldAll, _, cx| s.fold(true, true, cx)))
        .on_action(cx.listener(|s, _: &UnfoldAll, _, cx| s.fold(false, true, cx)))
        .on_action(line!(MoveLineUp, Up))
        .on_action(line!(MoveLineDown, Down))
        .on_action(line!(CopyLineUp, CopyUp))
        .on_action(line!(CopyLineDown, CopyDown))
        .on_action(line!(SelectLine, Select))
        .on_action(line!(DeleteLine, Delete))
        .on_action(line!(BlankLine, Blank))
        .on_action(cx.listener(|s, _: &SelectPageUp, _, cx| s.extend_page(false, cx)))
        .on_action(cx.listener(|s, _: &SelectPageDown, _, cx| s.extend_page(true, cx)))
        .on_action(cx.listener(|s, _: &SplitLine, w, cx| s.split_or_transpose(false, w, cx)))
        .on_action(cx.listener(|s, _: &Transpose, w, cx| s.split_or_transpose(true, w, cx)))
        .on_action(cx.listener(|s, _: &BlockComment, w, cx| s.block_comment(w, cx)))
        .on_action(
            cx.listener(|s, _: &MatchingBracket, _, cx| s.navigate(Navigation::Pair, false, cx)),
        )
        .on_action(
            cx.listener(|s, _: &ParentSyntax, _, cx| s.navigate(Navigation::Parent, false, cx)),
        )
        .on_action(cx.listener(|s, _: &SyntaxLeft, _, cx| s.navigate(Navigation::Left, false, cx)))
        .on_action(
            cx.listener(|s, _: &SyntaxRight, _, cx| s.navigate(Navigation::Right, false, cx)),
        )
        .on_action(cx.listener(|s, _: &ExtendLeft, _, cx| s.navigate(Navigation::Left, true, cx)))
        .on_action(cx.listener(|s, _: &ExtendRight, _, cx| s.navigate(Navigation::Right, true, cx)))
        .on_action(cx.listener(|s, _: &UndoSelection, w, cx| s.selection_history(false, w, cx)))
        .on_action(cx.listener(|s, _: &RedoSelection, w, cx| s.selection_history(true, w, cx)))
        .on_action(cx.listener(|s, _: &Reindent, w, cx| s.reindent(w, cx)))
        .on_action(cx.listener(|s, _: &ToggleTabFocus, _, cx| s.toggle_tab_focus(cx)))
        .capture_action(cx.listener(|s, _: &input::IndentInline, w, cx| s.tab_focus(false, w, cx)))
        .capture_action(cx.listener(|s, _: &input::OutdentInline, w, cx| s.tab_focus(true, w, cx)))
        .capture_action(cx.listener(|s, _: &input::Copy, w, cx| s.copy_line(false, w, cx)))
        .capture_action(cx.listener(|s, _: &input::Cut, w, cx| s.copy_line(true, w, cx)))
        .capture_action(cx.listener(|s, _: &input::Paste, w, cx| s.paste_line(w, cx)))
        .capture_action(cx.listener(|s, action: &input::Enter, w, cx| {
            if !action.secondary && !action.shift {
                s.markdown_marker(false, w, cx);
            }
        }))
        .capture_action(
            cx.listener(|s, _: &input::Backspace, w, cx| s.markdown_marker(true, w, cx)),
        )
}

type Selections = Vec<(Range<usize>, bool)>;

// No document copies. Never replay offsets from before a text edit, reload or IME commit.
#[derive(Default)]
pub(crate) struct Commands {
    history: VecDeque<Selections>,
    at: usize,
    revision: u64,
    tab_focus: bool,
    structure: Option<Structure>,
}

impl Commands {
    pub(crate) fn tab_moves_focus(&self) -> bool {
        self.tab_focus
    }

    pub(crate) fn new(editor: &EditorState) -> Self {
        let mut commands = Self::default();
        commands.observe(0, editor);
        commands
    }

    pub(crate) fn observe(&mut self, revision: u64, editor: &EditorState) {
        if self.revision != revision {
            self.revision = revision;
            self.at = 0;
            self.history.clear();
            self.structure = None;
        }
        if editor.is_composing() {
            return;
        }
        let selections = editor.selections();
        if self.history.get(self.at) == Some(&selections) {
            return;
        }
        self.history.truncate(self.at + 1);
        // CodeMirror keeps up to 200 selection updates per history event.
        if self.history.len() >= 201 {
            self.history.pop_front();
        }
        self.history.push_back(selections);
        self.at = self.history.len() - 1;
    }
}

#[derive(Clone, Copy)]
enum Line {
    Up,
    Down,
    CopyUp,
    CopyDown,
    Delete,
    Select,
    Blank,
}

fn rows(text: &Rope, range: &Range<usize>) -> (usize, usize) {
    let first = text.offset_to_point(range.start).row;
    let end = text.offset_to_point(range.end);
    let last = if end.column == 0 && end.row > first {
        end.row - 1
    } else {
        end.row
    };
    (first, last)
}

impl Workspace {
    fn selection_history(&mut self, forward: bool, w: &mut Window, cx: &mut Cx) {
        if self.composing(cx) {
            return;
        }
        let tab = &mut self.tabs[self.layout.active];
        let commands = &mut tab.commands;
        commands.observe(tab.revision, tab.editor.read(cx));
        let index = commands
            .at
            .wrapping_add_signed(if forward { 1 } else { -1 });
        if let Some(selections) = commands.history.get(index) {
            commands.at = index;
            tab.editor
                .update(cx, |s, cx| s.set_selections(selections.clone(), cx));
        } else if forward {
            // At a revision boundary let the editor replay its own history,
            // including its selections. Never reuse offsets across edits.
            w.dispatch_action(Box::new(input::Redo), cx);
        } else {
            w.dispatch_action(Box::new(input::Undo), cx);
        }
    }

    fn toggle_tab_focus(&mut self, cx: &mut Cx) {
        if self.composing(cx) {
            return;
        }
        let commands = &mut self.tabs[self.layout.active].commands;
        commands.tab_focus = !commands.tab_focus;
        self.notice = Some(
            if commands.tab_focus {
                self.tr("Tab 键切换焦点", "Tab moves focus")
            } else {
                self.tr("Tab 键缩进", "Tab indents")
            }
            .into(),
        );
        cx.notify();
    }

    fn tab_focus(&mut self, backwards: bool, w: &mut Window, cx: &mut Cx) {
        let tab = &self.tabs[self.layout.active];
        if !tab.editor.focus_handle(cx).is_focused(w) {
            return;
        }
        cx.stop_propagation();
        if self.composing(cx) {
            return;
        }
        if tab.commands.tab_focus {
            if backwards {
                w.focus_prev(cx);
            } else {
                w.focus_next(cx);
            }
        } else if backwards {
            w.dispatch_action(Box::new(input::Outdent), cx);
        } else {
            w.dispatch_action(Box::new(input::Indent), cx);
        }
    }

    fn occurrences(&mut self, all: bool, cx: &mut Cx) {
        if self.composing(cx) {
            return;
        }
        let tab = &self.tabs[self.layout.active];
        let words = WordRules::for_language(tab.syntax());
        let editor = &tab.editor;
        let state = editor.read(cx);
        let text = state.text();
        let mut range = state.selected_range();
        if range.is_empty() {
            let prev = text
                .chars_at(range.start)
                .reversed()
                .take_while(|c| words.contains(*c))
                .map(char::len_utf8)
                .sum::<usize>();
            let next = text
                .chars_at(range.end)
                .take_while(|c| words.contains(*c))
                .map(char::len_utf8)
                .sum::<usize>();
            range = range.start - prev..range.end + next;
            if range.is_empty() {
                return;
            }
            if !all {
                return editor.update(cx, |s, cx| s.set_selected_range(range, cx));
            }
        }
        let needle = text.slice(range.clone()).to_string();
        let mut selections = state.selections();
        if all {
            selections = text
                .to_string()
                .match_indices(&needle)
                .take(engine::MAX_SELECTIONS + 1)
                .map(|(i, _)| (i..i + needle.len(), false))
                .collect();
            if let Some(ix) = selections.iter().position(|(r, _)| *r == range) {
                selections.swap(0, ix);
            }
        } else {
            let matches = text.to_string();
            // Keep extending the same selection, skipping substrings when
            // the original selection spanned an entire word.
            if selections
                .iter()
                .any(|(r, _)| matches.get(r.clone()) != Some(&needle))
            {
                return;
            }
            let word =
                words.whole_word(&matches, &range) && needle.chars().all(|c| words.contains(c));
            let next = matches[range.end..]
                .match_indices(&needle)
                .map(|(i, _)| i + range.end)
                .chain(
                    matches[..range.start]
                        .match_indices(&needle)
                        .map(|(i, _)| i),
                )
                .map(|i| i..i + needle.len())
                .filter(|r| !word || words.whole_word(&matches, r))
                .find(|r| {
                    !selections
                        .iter()
                        .any(|(s, _)| s.start < r.end && s.end > r.start)
                });
            let Some(next) = next else {
                return;
            };
            selections.insert(0, (next, false));
        }
        if selections.len() > engine::MAX_SELECTIONS {
            return self.warn(
                self.tr("最多同时选择 1024 处。", "Select up to 1024 matches.")
                    .into(),
                cx,
            );
        }
        editor.update(cx, |s, cx| s.set_selections(selections, cx));
    }

    pub(crate) fn fold(&mut self, fold: bool, all: bool, cx: &mut Cx) {
        if self.composing(cx) {
            return;
        }
        let Some(tab) = self.tabs.get(self.layout.active) else {
            return;
        };
        tab.editor.update(cx, |s, cx| {
            if all {
                if fold {
                    // CodeMirror folds the visible outer regions only. Preserve
                    // nested ranges the user had already folded individually.
                    let mut previous_end = None;
                    let mut lines = Vec::new();
                    for candidate in s.fold_candidates() {
                        if previous_end.is_none_or(|end| candidate.start_line >= end) {
                            lines.push(candidate.start_line);
                            previous_end = Some(candidate.end_line);
                        }
                    }
                    s.set_initial_folded_lines(lines, cx);
                } else {
                    s.unfold_all(cx);
                }
                return;
            }
            // Selection heads in document order. Fold stops at the first
            // foldable head, whereas Unfold acts at every selected fold.
            let mut rows = s
                .selections()
                .into_iter()
                .map(|(range, reversed)| {
                    s.text()
                        .offset_to_point(if reversed { range.start } else { range.end })
                        .row
                })
                .collect::<Vec<_>>();
            rows.sort_unstable();
            rows.dedup();
            if fold {
                if let Some(row) = rows
                    .into_iter()
                    .find(|row| s.display_map().is_fold_candidate(*row))
                {
                    s.set_folded(row, true, cx);
                }
            } else {
                let mut folds = s.display_map().folded_ranges().iter().peekable();
                let mut opened = Vec::new();
                for row in rows {
                    while folds.peek().is_some_and(|r| r.end_line <= row) {
                        folds.next();
                    }
                    if let Some(range) = folds.peek().filter(|r| r.start_line <= row)
                        && opened.last() != Some(&range.start_line)
                    {
                        opened.push(range.start_line);
                    }
                }
                for row in opened {
                    s.set_folded(row, false, cx);
                }
            }
        });
    }
}
