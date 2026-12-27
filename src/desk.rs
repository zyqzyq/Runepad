//! Per-document presentation metadata. Bookmarks track buffer rows, never byte
//! offsets of a different revision. No file contents go into this layout data.
use super::*;
use component::input::{
    InputEdit, InputEditsEvent, LineDecoration, LineDecorationProvider, RopeExt,
};
use serde::{Deserialize, Serialize};
use std::{
    cell::RefCell,
    collections::{BTreeSet, VecDeque},
    ops::Range,
    rc::Rc,
};

pub(super) const LANGUAGES: &[(&str, &str)] = &[
    ("text", "Plain text"),
    ("bash", "Shell / Bash"),
    ("css", "CSS"),
    ("go", "Go"),
    ("html", "HTML"),
    ("ini", "INI"),
    ("java", "Java"),
    ("javascript", "JavaScript"),
    ("json", "JSON"),
    ("markdown", "Markdown"),
    ("properties", "Properties"),
    ("python", "Python"),
    ("rust", "Rust"),
    ("sql", "SQL"),
    ("toml", "TOML"),
    ("tsx", "TSX"),
    ("typescript", "TypeScript"),
    ("xml", "XML"),
    ("yaml", "YAML"),
];

// Keep language IDs for file detection, comments and old sessions without a grammar.
const BASIC_MODES: &[&str] = &["sql", "tsx"];

pub(super) fn register() {
    use component::highlighter::{LanguageConfig, LanguageRegistry};
    static REGISTER: std::sync::Once = std::sync::Once::new();
    REGISTER.call_once(|| {
        for &id in BASIC_MODES {
            LanguageRegistry::singleton().register(id, &LanguageConfig::plain(id));
        }
        for (id, grammar, query) in [
            (
                "xml",
                tree_sitter_xml::LANGUAGE_XML,
                tree_sitter_xml::XML_HIGHLIGHT_QUERY,
            ),
            (
                "ini",
                tree_sitter_ini::LANGUAGE,
                tree_sitter_ini::HIGHLIGHTS_QUERY,
            ),
            (
                "properties",
                tree_sitter_properties::LANGUAGE,
                tree_sitter_properties::HIGHLIGHTS_QUERY,
            ),
        ] {
            LanguageRegistry::singleton().register(
                id,
                &LanguageConfig::new(id, grammar.into(), vec![], query, "", ""),
            );
        }
    });
}

pub(super) fn has_syntax(language: &str) -> bool {
    language != "text" && !BASIC_MODES.contains(&language)
}

pub(super) fn apply_language(
    editor: &mut EditorState,
    language: &'static str,
    w: &mut Window,
    cx: &mut Context<EditorState>,
) {
    let syntax = has_syntax(language);
    editor.set_highlighter(language, cx);
    if !syntax {
        // An editor with no highlighter won't publish new fold candidates.
        editor.apply_highlighter_fold_candidates(Vec::new(), cx);
    }
    editor.set_folding(syntax, w, cx);
    editor.set_indent_guides(syntax, w, cx);
}

#[derive(Default, Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct SavedTools {
    pinned: bool,
    language: Option<String>,
    marks: Vec<usize>,
}

const MAX_BOOKMARKS: usize = 4096;

#[derive(Default)]
struct Bookmarks(RefCell<BTreeSet<usize>>);
impl LineDecorationProvider for Bookmarks {
    fn has_gutter_icons(&self) -> bool {
        !self.0.borrow().is_empty()
    }
    fn line_decorations(&self, rows: Range<usize>, cx: &App) -> Vec<LineDecoration> {
        let color = ui::Palette::new(cx).accent;
        self.0
            .borrow()
            .range(rows)
            .map(|&row| {
                LineDecoration::new(row)
                    .with_gutter_icon("icons/bookmark.svg", color)
                    .with_background(color.opacity(0.075))
            })
            .collect()
    }
}

// Kit replays a bulk command as a single span. Only the command knows which
// lines survived inside that span. Keep its sparse row pairs, never the text.
struct RowMap {
    step: i64,
    bytes: [usize; 3],
    rows: Vec<(usize, usize)>,
}

#[derive(Default)]
struct BulkEdits {
    pending: Option<RowMap>,
    undo: VecDeque<RowMap>,
    redo: Vec<RowMap>,
    replay: Option<bool>,
    step: i64,
    preedit: Option<(usize, usize)>,
}

impl BulkEdits {
    fn mapping(
        &mut self,
        edit: &InputEdit,
        marks: &mut BTreeSet<usize>,
        undo: Option<bool>,
        whole: bool,
    ) -> bool {
        // Count intervening multi-line edits too. An ordinary paste can have
        // exactly the same byte range and lengths as an earlier command.
        // Kit coalesces typing within a line and replays deletions one by one.
        if edit.old_end_position.row == edit.start_position.row
            && edit.new_end_position.row == edit.start_position.row
        {
            self.pending = None;
            return false;
        }
        let bytes = [edit.start_byte, edit.old_end_byte, edit.new_end_byte];
        let map = match undo {
            Some(true) => {
                self.step -= 1;
                if self.undo.back().is_none_or(|map| map.step != self.step) {
                    return false;
                }
                let reversed = [bytes[0], bytes[2], bytes[1]];
                self.undo.pop_back().filter(|map| map.bytes == reversed)
            }
            Some(false) => {
                self.step += 1;
                if self.redo.last().is_none_or(|map| map.step + 1 != self.step) {
                    return false;
                }
                self.redo.pop().filter(|map| map.bytes == bytes)
            }
            None => {
                self.step += 1;
                self.pending.take().filter(|map| map.bytes == bytes)
            }
        };
        let Some(map) = map else { return false };
        // A bookmark may have been toggled since the command. Don't restore
        // a removed mark or discard one added in the meantime.
        let mut mapped = BTreeSet::new();
        for &(a, b) in &map.rows {
            let (from, to) = if undo == Some(true) { (b, a) } else { (a, b) };
            if marks.contains(&from) {
                mapped.insert(to);
            }
        }
        for &(a, b) in &map.rows {
            marks.remove(if undo == Some(true) { &b } else { &a });
        }
        shift(marks, edit, whole);
        marks.extend(
            mapped
                .into_iter()
                .take(MAX_BOOKMARKS.saturating_sub(marks.len())),
        );
        if undo == Some(true) {
            self.redo.push(map);
        } else {
            self.undo.push_back(map);
            // At most Kit's 1,000 undo transactions and 512 KiB of row
            // pairs per tab, even with all 4,096 bookmark slots in use.
            while self.undo.len() > 1000
                || self.undo.iter().map(|m| m.rows.len()).sum::<usize>() > 8 * MAX_BOOKMARKS
            {
                self.undo.pop_front();
            }
        }
        true
    }
}

fn shift(marks: &mut BTreeSet<usize>, edit: &InputEdit, whole: bool) {
    let old = edit.old_end_position.row;
    let new = edit.new_end_position.row;
    if old == new || marks.is_empty() {
        return;
    }
    if whole {
        // A mark added after a bulk replacement has no saved source anchor.
        // Preserve its row if valid instead of collapsing it onto line one.
        marks.retain(|&row| row <= new);
        return;
    }
    *marks = marks
        .iter()
        .map(|&r| {
            if r > old || (r == old && edit.old_end_position.column == 0) {
                r - old + new
            } else {
                r.min(edit.start_position.row)
            }
        })
        .collect();
}

#[derive(Default)]
pub(super) struct TabTools {
    pub pinned: bool,
    pub mode: Option<&'static str>,
    marks: Rc<Bookmarks>,
    bulk: BulkEdits,
}
impl TabTools {
    pub fn from_session(data: Option<SavedTools>) -> Self {
        let data = data.unwrap_or_default();
        Self {
            pinned: data.pinned,
            mode: LANGUAGES
                .iter()
                .find(|(key, _)| Some(*key) == data.language.as_deref())
                .map(|x| x.0),
            marks: Rc::new(Bookmarks(RefCell::new(
                data.marks.into_iter().take(MAX_BOOKMARKS).collect(),
            ))),
            ..Default::default()
        }
    }
    pub fn snapshot(&self) -> Option<SavedTools> {
        let marks = self.marks.0.borrow();
        (self.pinned || self.mode.is_some() || !marks.is_empty()).then(|| SavedTools {
            pinned: self.pinned,
            language: self.mode.map(str::to_owned),
            marks: marks.iter().copied().collect(),
        })
    }
    pub fn attach(&self, editor: &Entity<EditorState>, cx: &mut Cx) {
        editor.update(cx, |s, cx| {
            s.create_line_decorations_collection(self.marks.clone(), cx);
        });
    }
    pub fn language(
        &self,
        doc: &Document,
        scratch: Option<&session::Scratch>,
        size: usize,
    ) -> &'static str {
        if doc.large_on_disk || size >= LARGE {
            return "text";
        }
        self.mode
            .unwrap_or_else(|| document_language(doc, scratch, size))
    }
    pub fn bookmark_rows(&self) -> Vec<usize> {
        self.marks.0.borrow().iter().copied().collect()
    }
    pub fn map_bookmarks(&mut self, span: Range<usize>, len: usize, rows: Vec<(usize, usize)>) {
        self.bulk.pending = (!rows.is_empty()).then_some(RowMap {
            step: self.bulk.step,
            bytes: [span.start, span.end, span.start + len],
            rows,
        });
    }
    pub fn preedit(&mut self, editor: &Entity<EditorState>, w: &mut Window, cx: &mut Cx) {
        if !self.marks.0.borrow().is_empty() {
            self.bulk.preedit = editor.update(cx, |s, cx| {
                let marked = s.marked_text_range(w, cx)?;
                let text = s.text();
                Some((
                    text.offset_utf16_to_offset(marked.start),
                    text.len() - text.offset_utf16_to_offset(marked.end),
                ))
            });
        }
    }
    pub fn end_preedit(&mut self) {
        self.bulk.preedit = None;
    }
    pub fn track(&mut self, event: &InputEditsEvent, previous: Option<&Rope>) {
        let mut marks = self.marks.0.borrow_mut();
        let bulk = &mut self.bulk;
        let undo = bulk.replay.take();
        if undo.is_none() {
            bulk.redo.clear();
        }
        let mut edits = event.edits().iter().peekable();
        while let Some((mut edit, mut text)) = edits.next().map(|(edit, text)| (*edit, text)) {
            // Kit emits one IME commit but replays each preedit on undo.
            // A chain rewriting exactly the last insertion is a single span.
            while let Some((next, after)) = edits.next_if(|(next, _)| {
                next.start_byte == edit.start_byte && next.old_end_byte == edit.new_end_byte
            }) {
                edit.new_end_byte = next.new_end_byte;
                edit.new_end_position = next.new_end_position;
                text = after;
            }
            let preedit = bulk.preedit.take();
            let full = edit.start_byte == 0 && edit.new_end_byte == text.len();
            let mut local = edit;
            // Kit reports a whole-buffer edit on IME commit. Only the
            // marked span changed; its prefix and suffix are unchanged.
            if full
                && let Some((start, tail)) = preedit
                && start + tail <= text.len().min(edit.old_end_byte)
            {
                local.start_byte = start;
                local.old_end_byte -= tail;
                local.new_end_byte -= tail;
                local.start_position = text.offset_to_point(start);
                local.new_end_position = text.offset_to_point(local.new_end_byte);
                if let Some(before) = previous.filter(|t| {
                    t.len() == edit.old_end_byte && t.lines_len() == edit.old_end_position.row + 1
                }) {
                    local.old_end_position = before.offset_to_point(local.old_end_byte);
                } else {
                    local.old_end_position.row = edit
                        .old_end_position
                        .row
                        .saturating_sub(edit.new_end_position.row - local.new_end_position.row);
                    local.old_end_position.column = usize::from(
                        local.old_end_byte != start || local.start_position.column != 0,
                    );
                }
            }
            let whole = full && preedit.is_none() && edit.old_end_byte != 0;
            if !bulk.mapping(&local, &mut marks, undo, whole) {
                shift(&mut marks, &local, whole);
            }
        }
    }
}
impl Tab {
    // Loading a whole buffer through set_value emits no InputEditsEvent.
    // Keep the original rows while a file is missing or deferred, then drop
    // any beyond the new end so they cannot reappear on later insertions.
    pub(super) fn prune_bookmarks(&mut self, cx: &App) {
        self.tools.bulk = BulkEdits::default();
        if !self.placeholder() {
            let rows = self.editor.read(cx).text().lines_len();
            self.tools.marks.0.borrow_mut().retain(|&row| row < rows);
        }
    }

    pub(super) fn syntax(&self) -> &'static str {
        self.tools
            .mode
            .unwrap_or_else(|| syntax_language(self.doc.path.as_deref(), self.scratch.as_ref()))
    }
}

impl Workspace {
    pub(super) fn bookmark_replay(&mut self, undo: Option<bool>, w: &Window, cx: &App) {
        if let Some(tab) = self.tabs.get_mut(self.layout.active)
            && tab.editor.focus_handle(cx).is_focused(w)
        {
            tab.tools.bulk.replay = undo;
        }
    }
    pub(super) fn reopen_closed(&mut self, w: &mut Window, cx: &mut Cx) {
        if self.loading || self.composing(cx) || self.native_dialog {
            return;
        }
        while let Some(path) = self.closed_paths.pop() {
            if self.open_tab(&path).is_some() {
                continue;
            }
            self.open_closed_path(path, w, cx);
            return;
        }
        self.warn(
            self.tr("没有可重新打开的文件", "No closed files to reopen")
                .into(),
            cx,
        );
    }
    pub(super) fn pin(&mut self, id: usize, cx: &mut Cx) {
        if self.composing(cx) {
            return;
        }
        let Some(index) = self.tabs.iter().position(|t| t.id == id) else {
            return;
        };
        let active = self.tabs[self.layout.active].id;
        let mut tab = self.tabs.remove(index);
        tab.tools.pinned = !tab.tools.pinned;
        let at = self.tabs.iter().take_while(|t| t.tools.pinned).count();
        self.tabs.insert(at, tab);
        self.layout.active = self.tabs.iter().position(|t| t.id == active).unwrap_or(at);
        self.tab_scroll.scroll_to_item(self.layout.active);
        self.schedule(cx);
        cx.notify();
    }
    pub(super) fn toggle_bookmark(&mut self, cx: &mut Cx) {
        if self.composing(cx) {
            return;
        }
        let Some(t) = self
            .tabs
            .get(self.layout.active)
            .filter(|t| !t.placeholder())
        else {
            return;
        };
        let row = t.editor.read(cx).cursor_position().line as usize;
        let mut marks = t.tools.marks.0.borrow_mut();
        if !marks.remove(&row) && marks.len() < MAX_BOOKMARKS {
            marks.insert(row);
        }
        drop(marks);
        t.editor.update(cx, |_, cx| cx.notify());
        self.schedule(cx);
        cx.notify();
    }
    pub(super) fn go_bookmark(&mut self, forward: bool, w: &mut Window, cx: &mut Cx) {
        if self.composing(cx) {
            return;
        }
        let Some(t) = self
            .tabs
            .get(self.layout.active)
            .filter(|t| !t.placeholder())
        else {
            return;
        };
        let editor = t.editor.read(cx);
        let row = editor.cursor_position().line as usize;
        let len = editor.text().lines_len();
        let marks = t.tools.marks.0.borrow();
        let at = if forward {
            marks
                .range(row + 1..len)
                .next()
                .or_else(|| marks.range(..len).next())
        } else {
            marks
                .range(..row)
                .next_back()
                .or_else(|| marks.range(..len).next_back())
        }
        .copied();
        drop(marks);
        if let Some(at) = at {
            t.editor.update(cx, |s, cx| {
                let target = Position::new(at as u32, 0);
                s.unfold_at(target, cx);
                s.set_cursor_position(target, w, cx)
            });
        } else {
            self.warn(
                self.tr("当前文档没有书签", "No bookmarks in this document")
                    .into(),
                cx,
            );
        }
    }
    pub(super) fn change_language(
        &mut self,
        id: usize,
        mode: Option<&'static str>,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        if self.composing(cx) {
            return;
        }
        let Some(tab) = self
            .tabs
            .get_mut(self.layout.active)
            .filter(|t| t.id == id && !t.placeholder())
        else {
            return;
        };
        let size = tab.editor.read(cx).text().len();
        if size >= LARGE || tab.doc.large_on_disk {
            self.warn(
                self.tr("大文件使用纯文本模式。", "Large files use plain text.")
                    .into(),
                cx,
            );
            return;
        }
        tab.tools.mode = mode;
        let language = tab.syntax();
        tab.editor
            .update(cx, |s, cx| apply_language(s, language, w, cx));
        self.refresh_preview(cx);
        self.schedule(cx);
        cx.notify();
    }
    pub(super) fn toggle_whitespace(&mut self, w: &mut Window, cx: &mut Cx) {
        if self.composing(cx) {
            return;
        }
        self.layout.whitespace = !self.layout.whitespace;
        for t in &self.tabs {
            t.editor.update(cx, |s, cx| {
                s.set_show_whitespaces(self.layout.whitespace, w, cx)
            });
        }
        self.schedule(cx);
        cx.notify();
    }
}

// Kit draws spaces and tabs. Add only the actual buffer newlines, never soft
// wraps. Clip to the editor viewport and bound work even across a large fold.
pub(super) fn line_ends(editor: Entity<EditorState>, color: Hsla) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, w, cx| {
            let s = editor.read(cx);
            let Some(rows) = s.visible_row_range() else {
                return;
            };
            let text = s.text();
            let mark: SharedString = "↵".into();
            let run = TextRun {
                len: mark.len(),
                font: font("monospace"),
                color: color.opacity(0.7),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let shaped = w.text_system().shape_line(mark, px(11.), &[run], None);
            let mut positions = vec![];
            let folds = s.display_map().folded_ranges();
            // The viewport includes the buffer rows hidden inside each fold.
            // Jump from its visible opening line straight to its closing line.
            let visible = std::iter::successors(Some(rows.start), |&row| {
                let next = folds
                    .binary_search_by_key(&row, |f| f.start_line)
                    .map_or(row + 1, |i| folds[i].end_line.max(row + 1));
                (next < rows.end).then_some(next)
            });
            for row in visible.take(512) {
                if row + 1 >= text.lines_len() {
                    break;
                }
                let i = text.line_end_offset(row);
                if let Some(area) = s.range_to_bounds(&(i..i)) {
                    let origin = area.origin + point(px(2.), px(0.));
                    if bounds.contains(&origin)
                        && origin.x + px(14.) < bounds.right()
                        && origin.y + area.size.height <= bounds.bottom()
                    {
                        positions.push((origin, area.size.height));
                    }
                }
            }
            for (origin, height) in positions {
                let _ = shaped.paint(origin, height, TextAlign::Left, None, w, cx);
            }
        },
    )
    .absolute()
    .inset_0()
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn grammar_registry_supports_each_new_extension() {
        register();
        for (name, lang) in [
            ("d.xml", "xml"),
            ("run.sh", "bash"),
            ("test.BASH", "bash"),
            ("script.Zsh", "bash"),
            ("view.jsx", "javascript"),
            ("logic.ts", "typescript"),
            ("a.go", "go"),
            ("demo.java", "java"),
            ("a.ini", "ini"),
            ("db.properties", "properties"),
        ] {
            assert_eq!(language(Some(Path::new(name))), lang);
            assert!(has_syntax(lang));
            assert!(
                component::highlighter::LanguageRegistry::singleton()
                    .language(lang)
                    .unwrap()
                    .has_grammar()
            );
            let syntax = component::highlighter::SyntaxHighlighter::new(lang);
            assert_eq!(syntax.language().as_ref(), lang);
        }
    }

    #[test]
    fn bash_parses_shell_commands_and_preserves_manual_selection() {
        register();
        let text = Rope::from("if test -f file; then\n  echo ok\nfi\n");
        let mut syntax = component::highlighter::SyntaxHighlighter::new("bash");
        assert!(syntax.update(None, &text, None));
        let root = syntax.tree().unwrap().root_node();
        assert!(!root.has_error());
        assert_eq!(root.named_child(0).unwrap().kind(), "if_statement");

        let saved = serde_json::from_str(r#"{"language":"bash"}"#).unwrap();
        let tools = TabTools::from_session(Some(saved));
        assert_eq!(tools.language(&Document::default(), None, 0), "bash");
        assert_eq!(tools.snapshot().unwrap().language.as_deref(), Some("bash"));
        assert_eq!(tools.language(&Document::default(), None, LARGE), "text");
    }

    #[test]
    fn basic_modes_preserve_extensions_and_session_metadata_without_grammars() {
        register();
        let registry = component::highlighter::LanguageRegistry::singleton();
        for (lang, names) in [
            ("sql", &["test.SQL", "schema.ddl", "data.DmL"][..]),
            ("tsx", &["view.TSX"]),
        ] {
            for name in names {
                assert_eq!(language(Some(Path::new(name))), lang);
            }
            assert!(!registry.language(lang).unwrap().has_grammar());
            assert!(!has_syntax(lang));
            let saved = serde_json::from_value(serde_json::json!({"language": lang})).unwrap();
            let tools = TabTools::from_session(Some(saved));
            assert_eq!(tools.language(&Document::default(), None, 0), lang);
            assert_eq!(tools.snapshot().unwrap().language.as_deref(), Some(lang));
            assert_eq!(tools.language(&Document::default(), None, LARGE), "text");
        }
        let scratch = session::Scratch {
            name: "view.tsx".into(),
            language: "javascript".into(),
        };
        assert_eq!(syntax_language(None, Some(&scratch)), "tsx");
    }

    #[test]
    fn old_layout_defaults_and_bad_mode_does_not_discard_pin() {
        let layout: Layout = serde_json::from_str(r#"{"root":"notes","active":0}"#).unwrap();
        assert!(layout.tab_tools.is_empty());
        assert!(layout.recent_folders.is_empty());
        let tools = TabTools::from_session(Some(SavedTools {
            pinned: true,
            language: Some("unknown".into()),
            marks: vec![4, 2, 4],
        }));
        assert!(tools.mode.is_none() && tools.pinned);
        assert_eq!(tools.snapshot().unwrap().marks, [2, 4]);
    }
}

#[cfg(all(test, feature = "ui-tests"))]
mod ui_tests {
    use super::SavedTools;
    use crate::{Document, Layout, ui_tests::Fixture};
    use gpui_kit::{AppContext, EntityInputHandler, TestAppContext, test::TestWindowExt};
    use std::fs;

    #[gpui_kit::test]
    fn switching_to_sql_clears_previous_folds_and_keeps_comments(cx: &mut TestAppContext) {
        let original = "SELECT 1\nFROM t\nWHERE id = 1;";
        let app = Fixture::new(cx, original);
        cx.update_window(app.window.into(), |_, w, cx| {
            app.view.update(cx, |s, cx| {
                let id = s.tabs[0].id;
                let editor = s.tabs[0].editor.clone();
                s.change_language(id, Some("rust"), w, cx);
                editor.update(cx, |e, cx| {
                    e.apply_highlighter_fold_candidates(
                        vec![gpui_kit::component::input::FoldRange::new(0, 2)],
                        cx,
                    );
                    assert!(e.set_folded(0, true, cx));
                });
                s.change_language(id, Some("sql"), w, cx);
                let state = editor.read(cx);
                assert_eq!(state.language_name().as_ref(), "sql");
                assert!(state.fold_candidates().is_empty());
                assert!(state.display_map().folded_ranges().is_empty());
            });
        })
        .unwrap();
        app.shortcut(cx, "/");
        assert!(app.text(cx).starts_with("-- SELECT 1"));
        app.shortcut(cx, "/");
        assert_eq!(app.text(cx), original);
        app.shortcut(cx, "a");
        app.key(cx, "alt-shift-a");
        assert_eq!(app.text(cx), format!("/* {original} */"));
        app.key(cx, "alt-shift-a");
        assert_eq!(app.text(cx), original);
    }

    #[gpui_kit::test]
    fn ime_commit_shifts_bookmarks_after_multiline_selection(cx: &mut TestAppContext) {
        let app = Fixture::new(cx, "a\nb\nc\nd");
        app.key(cx, "down");
        app.key(cx, "down");
        app.key(cx, "down");
        app.shortcut(cx, "f2");
        let marks = |cx: &mut TestAppContext| {
            cx.update(|cx| app.view.read(cx).tabs[0].tools.bookmark_rows())
        };
        assert_eq!(marks(cx), [3]);
        let editor = cx.update(|cx| app.view.read(cx).tabs[0].editor.clone());
        cx.update_window(app.window.into(), |_, w, cx| {
            editor.update(cx, |e, cx| {
                e.set_selected_range(0..3, cx);
                e.replace_and_mark_text_in_range(None, "zhong", Some(5..5), w, cx);
            })
        })
        .unwrap();
        cx.update_window(app.window.into(), |_, w, cx| {
            editor.update(cx, |e, cx| {
                e.replace_text_in_range(None, "\u{4e2d}", w, cx);
            })
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(app.text(cx), "\u{4e2d}\nc\nd");
        assert_eq!(marks(cx), [2]);
        app.shortcut(cx, "z");
        assert_eq!(app.text(cx), "a\nb\nc\nd");
        assert_eq!(marks(cx), [3]);
    }

    #[gpui_kit::test]
    fn multiline_ime_preserves_bookmark_at_selection_end(cx: &mut TestAppContext) {
        let app = Fixture::new(cx, "🙂\na\nb\nc");
        app.key(cx, "down");
        app.key(cx, "down");
        app.shortcut(cx, "f2");
        let editor = cx.update(|cx| app.view.read(cx).tabs[0].editor.clone());
        cx.update_window(app.window.into(), |_, w, cx| {
            editor.update(cx, |e, cx| {
                e.set_selected_range(0.."🙂\na\n".len(), cx);
                e.replace_and_mark_text_in_range(None, "zhong", Some(5..5), w, cx);
            })
        })
        .unwrap();
        cx.update_window(app.window.into(), |_, w, cx| {
            editor.update(cx, |e, cx| e.replace_text_in_range(None, "中\n", w, cx));
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(app.text(cx), "中\nb\nc");
        cx.update(|cx| {
            assert_eq!(app.view.read(cx).tabs[0].tools.bookmark_rows(), [1]);
        });
    }

    #[gpui_kit::test]
    fn bookmark_jump_reveals_folded_target(cx: &mut TestAppContext) {
        let app = Fixture::new(cx, "fn main() {\n    let i = 1;\n}\n");
        app.key(cx, "down");
        app.shortcut(cx, "f2");
        app.key(cx, "up");
        cx.update_window(app.window.into(), |_, w, cx| {
            app.view.update(cx, |s, cx| {
                let editor = s.tabs[0].editor.clone();
                editor.update(cx, |e, cx| {
                    e.set_highlighter("rust", cx);
                    e.set_folding(true, w, cx);
                    e.apply_highlighter_fold_candidates(
                        vec![gpui_kit::component::input::FoldRange::new(0, 2)],
                        cx,
                    );
                    assert!(e.set_folded(0, true, cx));
                });
                s.go_bookmark(true, w, cx);
                let row = editor.read(cx).cursor_position().line;
                let hidden = editor.update(cx, |e, cx| e.unfold_at(crate::Position::new(1, 0), cx));
                assert_eq!((row, hidden), (1, false));
            })
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn replace_all_maps_intervening_bookmarks_and_preserves_selection_count(
        cx: &mut TestAppContext,
    ) {
        let app = Fixture::new(cx, "x\nfirst\nx\nlast");
        app.key(cx, "down");
        app.shortcut(cx, "f2");
        app.key(cx, "down");
        app.key(cx, "down");
        app.shortcut(cx, "f2");
        let marks = |cx: &mut TestAppContext| {
            cx.update(|cx| app.view.read(cx).tabs[0].tools.bookmark_rows())
        };
        app.shortcut(cx, "f");
        app.input(cx, "x");
        app.key(cx, "tab");
        app.input(cx, r"1\n2");
        cx.update_window(app.window.into(), |_, w, cx| w.click("rx-all", cx))
            .unwrap();
        cx.run_until_parked();
        assert_eq!(app.text(cx), "1\n2\nfirst\n1\n2\nlast");
        assert_eq!(app.selections(cx).len(), 1);
        assert_eq!(marks(cx), [2, 5]);
        app.key(cx, "escape");
        app.shortcut(cx, "z");
        assert_eq!(marks(cx), [1, 3]);
        app.shortcut(cx, "shift-z");
        assert_eq!(marks(cx), [2, 5]);
    }

    #[gpui_kit::test]
    fn pinned_tabs_do_not_cross_boundary_and_modes_survive_snapshots(cx: &mut TestAppContext) {
        let app = Fixture::new(cx, "untouched");
        cx.update_window(app.window.into(), |_, w, cx| {
            app.view.update(cx, |s, cx| {
                let first = s.tabs[0].id;
                s.new_tab(w, cx);
                let second = s.tabs[1].id;
                s.pin(second, cx);
                s.reorder_tab(first, second, cx);
                assert_eq!(s.tabs[0].id, second);
                assert_eq!(s.layout.active, 0);
                s.change_language(second, Some("sql"), w, cx);
                s.toggle_whitespace(w, cx);
                assert_eq!(s.tabs[0].editor.read(cx).language_name().as_ref(), "sql");
                assert!(!s.tabs[0].dirty);
                assert!(s.snapshot(cx).layout.tab_tools[&0].pinned);
                assert_eq!(
                    s.snapshot(cx).layout.tab_tools[&0].language.as_deref(),
                    Some("sql")
                );
                s.pin(second, cx);
                assert!(!s.tabs[0].tools.pinned);
                s.activate(1, w, cx);
            });
        })
        .unwrap();
        app.render(cx);
        assert_eq!(app.text(cx), "untouched");
    }

    #[gpui_kit::test]
    fn bookmarks_track_insertions_and_wrap_without_changing_text(cx: &mut TestAppContext) {
        let mut layout = Layout::default();
        layout.tab_tools.insert(
            0,
            SavedTools {
                marks: vec![20],
                ..Default::default()
            },
        );
        let app = Fixture::restore(
            cx,
            layout,
            Document::default(),
            Some("abc\ndef\nghi".into()),
        );
        cx.update(|cx| assert!(app.view.read(cx).snapshot(cx).layout.tab_tools.is_empty()));
        app.key(cx, "down");
        app.shortcut(cx, "f2");
        app.key(cx, "up");
        app.input(cx, "title\n");
        app.key(cx, "f2");
        cx.update(|cx| {
            let snap = app.view.read(cx).snapshot(cx);
            assert_eq!(snap.tabs[0].position.0, 2);
            assert_eq!(snap.layout.tab_tools[&0].marks, [2]);
        });
        assert_eq!(app.text(cx), "title\nabc\ndef\nghi");
    }

    #[gpui_kit::test]
    fn missing_file_keeps_bookmarks_until_successful_reload(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("project.txt");
        fs::write(&path, "one\ntwo\nthree").unwrap();
        let (doc, _) = crate::storage::read(&path).unwrap();
        fs::remove_file(&path).unwrap();
        let mut layout = Layout::default();
        layout.tab_tools.insert(
            0,
            SavedTools {
                marks: vec![1, 2],
                ..Default::default()
            },
        );
        let app = Fixture::restore(cx, layout, doc, None);
        cx.update(|cx| {
            let s = app.view.read(cx);
            assert!(s.tabs[0].placeholder());
            assert_eq!(s.snapshot(cx).layout.tab_tools[&0].marks, [1, 2]);
        });
        fs::write(&path, "one\ntwo").unwrap();
        cx.update_window(app.window.into(), |_, w, cx| {
            app.view
                .update(cx, |s, cx| s.read_again(0, true, None, w, cx));
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(app.text(cx), "one\ntwo");
        cx.update(|cx| {
            assert_eq!(
                app.view.read(cx).snapshot(cx).layout.tab_tools[&0].marks,
                [1]
            );
        });
    }

    #[cfg(any(unix, windows))]
    #[gpui_kit::test]
    fn reopen_skips_alias_for_an_already_open_file(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let current = temp.path().join("current.txt");
        let other = temp.path().join("other.txt");
        fs::write(&current, "current").unwrap();
        fs::write(&other, "other").unwrap();
        #[cfg(unix)]
        let alias = {
            let link = temp.path().join("link");
            std::os::unix::fs::symlink(temp.path(), &link).unwrap();
            link.join("current.txt")
        };
        #[cfg(windows)]
        let alias = temp.path().join("CURRENT.txt");
        let (doc, _) = crate::storage::read(&current).unwrap();
        let app = Fixture::with_tab(cx, doc, None);
        cx.update(|cx| {
            app.view
                .update(cx, |s, _| s.closed_paths = vec![other, alias])
        });
        app.shortcut(cx, "shift-t");
        assert_eq!(app.text(cx), "other");
        cx.update(|cx| {
            let state = app.view.read(cx);
            assert_eq!(state.tabs.len(), 2);
            assert!(state.closed_paths.is_empty());
        });
    }

    #[gpui_kit::test]
    fn reopen_closed_reads_disk_and_survives_empty_tab(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("中文.txt");
        fs::write(&path, "one").unwrap();
        let (doc, _) = crate::storage::read(&path).unwrap();
        let app = Fixture::with_tab(cx, doc, None);
        app.shortcut(cx, "w");
        assert_eq!(app.text(cx), "");
        fs::write(&path, "two").unwrap();
        app.shortcut(cx, "shift-t");
        assert_eq!(app.text(cx), "two");
    }
}
