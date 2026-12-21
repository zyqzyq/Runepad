//! Resolve commands against the Kit grammar on demand. Keep only the parsed
//! tree for this revision. Never retain the highlighter or its source Rope.
use super::*;
use component::highlighter::SyntaxHighlighter;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Navigation {
    Parent,
    Pair,
    Left,
    Right,
}

type Resolve = dyn Fn(Range<usize>, Navigation) -> Option<Range<usize>>;
pub(super) struct Structure {
    language: SharedString,
    resolve: Box<Resolve>,
}

pub(super) fn parsed(editor: &EditorState) -> Option<SyntaxHighlighter> {
    let lang = editor.language_name();
    if lang.as_ref() == "text" || editor.text().len() >= LARGE {
        return None;
    }
    let mut parser = SyntaxHighlighter::new(&lang);
    parser
        .update(None, editor.text(), Some(Duration::from_millis(50)))
        .then_some(parser)
}

pub(super) fn pair(open: &str, close: &str) -> bool {
    matches!((open, close), ("(", ")") | ("[", "]") | ("{", "}"))
}

impl Structure {
    fn new(editor: &EditorState) -> Self {
        let tree = parsed(editor).and_then(|parser| parser.tree().cloned());
        let resolve = move |range: Range<usize>, nav: Navigation| {
            let root = tree.as_ref()?.root_node();
            if nav == Navigation::Parent {
                let mut node = root.named_descendant_for_byte_range(range.start, range.end)?;
                while node.byte_range() == range {
                    node = node.parent()?;
                }
                return Some(node.byte_range());
            }
            let node = root.descendant_for_byte_range(range.start, range.end)?;
            if let Some(parent) = node.parent()
                && let Some(first) = parent.child(0)
                && let Some(last) = parent.child(parent.child_count().saturating_sub(1))
                && pair(first.kind(), last.kind())
                && ((node == first && nav != Navigation::Left)
                    || (node == last && nav != Navigation::Right))
            {
                return Some(first.start_byte()..last.end_byte());
            }
            (nav != Navigation::Pair && !node.is_missing() && node.child_count() == 0)
                .then(|| node.byte_range())
        };
        Self {
            language: editor.language_name(),
            resolve: Box::new(resolve),
        }
    }

    fn selection(
        &self,
        text: &Rope,
        selection: &(Range<usize>, bool),
        nav: Navigation,
        extend: bool,
    ) -> Option<(Range<usize>, bool)> {
        let (range, reversed) = selection;
        let (cursor, anchor) = if *reversed {
            (range.start, range.end)
        } else {
            (range.end, range.start)
        };
        if nav == Navigation::Parent {
            if let Some(parent) = (self.resolve)(range.clone(), nav) {
                return Some((parent, true));
            }
            return range
                .is_empty()
                .then(|| word(text, cursor))
                .flatten()
                .map(|r| (r, true));
        }
        let at = if nav == Navigation::Pair {
            let mut found = None;
            for index in [cursor, cursor.saturating_sub(1)] {
                if index >= text.len() || !text.is_char_boundary(index) {
                    continue;
                }
                if let Some(r) = (self.resolve)(index..index + 1, nav) {
                    found = Some(if cursor == r.start {
                        r.end
                    } else if cursor == r.end {
                        r.start
                    } else if index == r.start {
                        r.end - 1
                    } else {
                        r.start + 1
                    });
                    break;
                }
            }
            found.or_else(|| plain_pair(text, cursor))?
        } else {
            let forward = nav == Navigation::Right;
            let mut index = cursor;
            if forward {
                index += text
                    .chars_at(cursor)
                    .take(65536)
                    .take_while(|c| c.is_whitespace())
                    .map(char::len_utf8)
                    .sum::<usize>();
            } else {
                index -= text
                    .chars_at(cursor)
                    .reversed()
                    .take(65536)
                    .take_while(|c| c.is_whitespace())
                    .map(char::len_utf8)
                    .sum::<usize>();
                index = index.checked_sub(text.chars_at(index).reversed().next()?.len_utf8())?;
            }
            let end = index + text.char_at(index)?.len_utf8();
            let token = (self.resolve)(index..end, nav)
                .or_else(|| word(text, index))
                .unwrap_or(index..end);
            if forward { token.end } else { token.start }
        };
        let anchor = if extend { anchor } else { at };
        Some((anchor.min(at)..anchor.max(at), at < anchor))
    }
}

fn word(text: &Rope, index: usize) -> Option<Range<usize>> {
    if !text.char_at(index).is_some_and(engine::word_char) {
        return None;
    }
    let before = text
        .chars_at(index)
        .reversed()
        .take(65536)
        .take_while(|c| engine::word_char(*c))
        .map(char::len_utf8)
        .sum::<usize>();
    let after = text
        .chars_at(index)
        .take(65536)
        .take_while(|c| engine::word_char(*c))
        .map(char::len_utf8)
        .sum::<usize>();
    Some(index - before..index + after)
}

fn plain_pair(text: &Rope, cursor: usize) -> Option<usize> {
    for index in [cursor, cursor.saturating_sub(1)] {
        if !text.is_char_boundary(index) {
            continue;
        }
        let Some(c) = text.char_at(index) else {
            continue;
        };
        let Some(pos) = "()[]{}".find(c) else {
            continue;
        };
        let other = "()[]{}".as_bytes()[pos ^ 1] as char;
        let forward = pos % 2 == 0;
        let mut offset = index;
        let mut depth = 0;
        let chars: Box<dyn Iterator<Item = char> + '_> = if forward {
            Box::new(text.chars_at(index))
        } else {
            Box::new(text.chars_at(index + 1).reversed())
        };
        for ch in chars.take(65536) {
            if ch == c {
                depth += 1;
            }
            if ch == other {
                depth -= 1;
            }
            if depth == 0 {
                return Some(if index == cursor { offset + 1 } else { offset });
            }
            offset = if forward {
                offset + ch.len_utf8()
            } else {
                offset.saturating_sub(ch.len_utf8())
            };
        }
    }
    None
}

impl Workspace {
    pub(super) fn navigate(&mut self, nav: Navigation, extend: bool, cx: &mut Cx) {
        if self.composing(cx) {
            return;
        }
        let tab = &mut self.tabs[self.layout.active];
        let state = tab.editor.read(cx);
        tab.commands.observe(tab.revision, state);
        let syntax = &mut tab.commands.structure;
        if syntax
            .as_ref()
            .is_none_or(|s| s.language != state.language_name())
        {
            *syntax = Some(Structure::new(state));
        }
        let Some(syntax) = syntax else {
            return;
        };
        let selections = state
            .selections()
            .into_iter()
            .map(|sel| {
                syntax
                    .selection(state.text(), &sel, nav, extend)
                    .unwrap_or(sel)
            })
            .collect();
        tab.editor
            .update(cx, |s, cx| s.set_selections(selections, cx));
    }

    pub(super) fn reindent(&mut self, w: &mut Window, cx: &mut Cx) {
        if self.composing(cx) {
            return;
        }
        let tab = &self.tabs[self.layout.active];
        let state = tab.editor.read(cx);
        let width = self.tab_size().tab_size;
        let language = state.language_name();
        // CodeMirror's Markdown indent service deliberately returns null.
        if language == "markdown" {
            return;
        }
        if !matches!(
            language.as_ref(),
            "rust" | "javascript" | "typescript" | "tsx" | "css" | "json" | "python" | "yaml"
        ) {
            return self.warn(
                self.tr(
                    "当前语言不支持自动重排缩进。",
                    "Reindentation unavailable for this language.",
                )
                .into(),
                cx,
            );
        }
        let Some(parser) = parsed(state) else {
            return;
        };
        let Some(root) = parser
            .tree()
            .map(|t| t.root_node())
            .filter(|n| !n.has_error())
        else {
            return self.warn(
                self.tr(
                    "语法不完整，已保留缩进。",
                    "Incomplete syntax. Indentation unchanged.",
                )
                .into(),
                cx,
            );
        };
        let text = state.text();
        let mut selections = state.selections();
        let changes = if matches!(language.as_ref(), "python" | "yaml") {
            let Some(changes) = indentation::checked(&language, text, &parser, &selections, width)
            else {
                return self.warn(
                    self.tr(
                        "缩进可能改变文档结构，已保留原文。",
                        "Indentation may change the document structure. Text left unchanged.",
                    )
                    .into(),
                    cx,
                );
            };
            changes
        } else {
            let mut changes = edits::Changes::default();
            let mut added = 0;
            for row in edits::selected_rows(text, &selections) {
                let line = text.slice_line(row).to_string();
                let body = line.trim_start_matches([' ', '\t']);
                let at = text.line_start_offset(row) + line.len() - body.len();
                let mut depth = 0usize;
                let mut node = root.descendant_for_byte_range(at, at.saturating_add(1));
                let mut keep = body.is_empty();
                while let Some(n) = node {
                    if n.kind().contains("string")
                        || n.kind().contains("comment")
                        || n.kind().contains("jsx_text")
                    {
                        keep |= n.start_position().row < row;
                    }
                    if let Some(open) = n.child(0)
                        && let Some(close) = n.child(n.child_count().saturating_sub(1))
                        && pair(open.kind(), close.kind())
                        && open.start_position().row < row
                        && close.start_byte() > at
                    {
                        depth += 1;
                        if depth > 128 {
                            return;
                        }
                    }
                    node = n.parent();
                }
                if !keep {
                    let indent = " ".repeat(depth * width);
                    if line[..line.len() - body.len()] != indent {
                        added += indent.len();
                        if added > 4 * LARGE {
                            return;
                        }
                        changes.push(text.line_start_offset(row)..at, indent);
                    }
                }
            }
            changes
        };
        for (range, _) in &mut selections {
            *range = changes.map(range.start)..changes.map(range.end);
        }
        tab.editor
            .update(cx, |s, cx| changes.apply(s, selections, w, cx));
    }
}
