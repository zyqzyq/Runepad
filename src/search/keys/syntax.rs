//! Resolve commands against the Kit grammar on demand. Keep only the parsed
//! tree for this revision. Never retain the highlighter or its source Rope.
use super::*;
use component::highlighter::SyntaxHighlighter;
use std::{cell::RefCell, time::Instant};

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Navigation {
    Parent,
    Pair,
    Left,
    Right,
}

type Resolve = dyn Fn(&Rope, Range<usize>, Navigation, Instant) -> Option<Range<usize>>;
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
        let markdown = editor.language_name() == "markdown";
        // Markdown block trees don't describe inline markup. Parse only the
        // active paragraph, reusing that tree across successive commands.
        let inline = RefCell::new(None);
        let resolve = move |text: &Rope,
                            range: Range<usize>,
                            nav: Navigation,
                            deadline: Instant| {
            let mut cached = inline.borrow_mut();
            let Some(mut root) = tree.as_ref().map(|tree| tree.root_node()) else {
                return if nav == Navigation::Pair {
                    plain_pair(text, range.start, |_| true)
                } else {
                    None
                };
            };
            let mut paragraph = None;
            if markdown && nav != Navigation::Pair {
                let mut block = root.descendant_for_byte_range(range.start, range.end);
                while let Some(region) = block {
                    block = region.parent();
                    if region.kind() != "inline" || region.byte_range() == range {
                        continue;
                    }
                    let span = region.byte_range();
                    if cached.as_ref().is_none_or(|(key, _)| *key != span) {
                        let Some(time) = deadline.checked_duration_since(Instant::now()) else {
                            break;
                        };
                        if time.is_zero() || span.len() > 65536 {
                            break;
                        }
                        let mut parser = SyntaxHighlighter::new("markdown_inline");
                        if !parser.update(None, &Rope::from(text.slice(span.clone())), Some(time)) {
                            break;
                        }
                        *cached = Some((span.clone(), parser.tree()?.clone()));
                    }
                    root = cached.as_ref()?.1.root_node();
                    paragraph = Some(span.start);
                    break;
                }
            }
            let offset = paragraph.unwrap_or(0);
            let range = range.start - offset..range.end - offset;
            let mut node = if nav == Navigation::Parent {
                // Resolve both sides at a boundary. The token to the right
                // wins unless it encloses the one that just ended.
                let mut node = root
                    .descendant_for_byte_range(range.start, range.end.max(range.start + 1))
                    .unwrap_or(root);
                if range.is_empty()
                    && range.start > 0
                    && let Some(left) = root.descendant_for_byte_range(range.start - 1, range.start)
                    && left.start_byte() >= node.start_byte()
                    && left.end_byte() <= node.end_byte()
                {
                    node = left;
                }
                while node.byte_range() == range
                    || matches!(node.kind(), "link_text" | "image_description")
                {
                    node = node.parent()?;
                }
                if node.parent().is_none() && paragraph.is_none() {
                    return None;
                }
                node
            } else if nav == Navigation::Pair {
                root.descendant_for_byte_range(range.start, range.end)?
            } else {
                let at = range.start;
                let forward = nav == Navigation::Right;
                let mut node = root
                    .descendant_for_byte_range(at.saturating_sub(1), at + 1)
                    .unwrap_or(root);
                // Start at the smallest node strictly enclosing the cursor,
                // then descend in the requested direction past separators.
                while node.parent().is_some()
                    && (node.start_byte() == at
                        || node.end_byte() == at
                        || matches!(node.kind(), "link_text" | "image_description"))
                {
                    node = node.parent()?;
                }
                while node.kind() != "string" {
                    let mut next = if forward {
                        node.first_child_for_byte(at)
                    } else {
                        match node.first_child_for_byte(at) {
                            Some(child) => child.prev_sibling(),
                            None => node.child(node.child_count().saturating_sub(1)),
                        }
                    };
                    while let Some(child) = next.filter(|child| {
                        matches!(
                            child.kind(),
                            "," | "." | ":" | ";" | "link_text" | "image_description"
                        )
                    }) {
                        next = if forward {
                            child.next_sibling()
                        } else {
                            child.prev_sibling()
                        };
                    }
                    let Some(child) = next else { break };
                    node = child;
                }
                node
            };
            if node.parent().is_some_and(|p| p.kind() == "string") {
                node = node.parent()?;
            }
            // Index expressions have a receiver before the opening bracket.
            // Only inspect a bounded prefix, even for large array literals.
            if nav != Navigation::Parent
                && paragraph.is_none()
                && let Some(parent) = node.parent()
                && let Some(last) = parent.child(parent.child_count().saturating_sub(1))
                && let Some(first) = (0..parent.child_count().min(4))
                    .filter_map(|i| parent.child(i))
                    .find(|first| pair(first.kind(), last.kind()))
                && !last.is_missing()
                && ((node == first && nav != Navigation::Left)
                    || (node == last && nav != Navigation::Right))
            {
                return Some(first.start_byte()..last.end_byte());
            }
            if nav == Navigation::Pair {
                // A ')' inside a string must not jump to the '(' surrounding
                // the call. CodeMirror's fallback only counts like tokens.
                let scope = |index| {
                    let token = root.descendant_for_byte_range(index, index + 1)?;
                    Some(match token.kind() {
                        "(" | ")" | "[" | "]" | "{" | "}" => "bracket",
                        kind => kind,
                    })
                };
                let category = scope(range.start);
                return plain_pair(text, range.start, |at| scope(at) == category);
            }
            let mut bytes = node.byte_range();
            // Tree-sitter reports each '*' in '**' separately. CodeMirror
            // treats the opening and closing strong markers as units.
            if node.kind() == "emphasis_delimiter"
                && let Some(parent) = node.parent().filter(|p| p.kind() == "strong_emphasis")
            {
                let strong = parent.byte_range();
                bytes = if bytes.start < strong.start + 2 {
                    strong.start..strong.start + 2
                } else {
                    strong.end.saturating_sub(2)..strong.end
                };
            }
            let moved = match nav {
                Navigation::Parent => bytes != range,
                Navigation::Left => bytes.start < range.start,
                Navigation::Right => bytes.end > range.start,
                Navigation::Pair => false,
            };
            (moved && !node.is_missing() && bytes.end + offset <= text.len())
                .then_some(bytes.start + offset..bytes.end + offset)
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
        deadline: Instant,
    ) -> Option<(Range<usize>, bool)> {
        let (range, reversed) = selection;
        let (cursor, anchor) = if *reversed {
            (range.start, range.end)
        } else {
            (range.end, range.start)
        };
        if nav == Navigation::Parent {
            if let Some(parent) = (self.resolve)(text, range.clone(), nav, deadline) {
                return Some((parent, true));
            }
            return range
                .is_empty()
                .then(|| word(text, cursor))
                .flatten()
                .map(|r| (r, true));
        }
        let at = if nav == Navigation::Pair {
            let index = bracket(text, cursor)?;
            let r = (self.resolve)(text, index..index + 1, nav, deadline)?;
            if cursor == r.start {
                r.end
            } else if cursor == r.end {
                r.start
            } else if index == r.start {
                r.end - 1
            } else {
                r.start + 1
            }
        } else if let Some(token) = (self.resolve)(text, cursor..cursor, nav, deadline) {
            if nav == Navigation::Right {
                token.end
            } else {
                token.start
            }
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
            let token = word(text, index).unwrap_or(index..end);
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

fn bracket(text: &Rope, cursor: usize) -> Option<usize> {
    let before = cursor.checked_sub(1);
    // Prefer a pair surrounding the previous token at a boundary like ")[";
    // for an empty pair the two inward-facing alternatives follow.
    [
        (before, ")]}"),
        (Some(cursor), "([{"),
        (before, "([{"),
        (Some(cursor), ")]}"),
    ]
    .into_iter()
    .find_map(|(index, kinds)| {
        let index = index.filter(|&i| i < text.len() && text.is_char_boundary(i))?;
        let c = text.char_at(index)?;
        kinds.contains(c).then_some(index)
    })
}

fn plain_pair(
    text: &Rope,
    index: usize,
    same_token: impl Fn(usize) -> bool,
) -> Option<Range<usize>> {
    let forward = "([{".contains(text.char_at(index)?);
    let mut offset = index;
    let mut depth = 0;
    let chars: Box<dyn Iterator<Item = char> + '_> = if forward {
        Box::new(text.chars_at(index))
    } else {
        Box::new(text.chars_at(index + 1).reversed())
    };
    for ch in chars.take(65536) {
        if let Some(pos) = "()[]{}".find(ch)
            && same_token(offset)
        {
            if (pos % 2 == 0) == forward {
                depth += 1;
            } else {
                depth -= 1;
                if depth == 0 {
                    return Some(offset.min(index)..offset.max(index) + 1);
                }
            }
        }
        offset = if forward {
            offset + ch.len_utf8()
        } else {
            offset.saturating_sub(ch.len_utf8())
        };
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
        let deadline = Instant::now() + Duration::from_millis(50);
        let selections: Selections = state
            .selections()
            .into_iter()
            .map(|sel| {
                syntax
                    .selection(state.text(), &sel, nav, extend, deadline)
                    .unwrap_or(sel)
            })
            .collect();
        tab.editor.update(cx, |s, cx| {
            if !s.display_map().folded_ranges().is_empty() {
                for (range, reversed) in &selections {
                    let head = if *reversed { range.start } else { range.end };
                    s.unfold_at(s.text().offset_to_position(head), cx);
                }
            }
            s.set_selections(selections, cx)
        });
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
        if parser.tree().is_none_or(|t| t.root_node().has_error()) {
            return self.warn(
                self.tr(
                    "语法不完整，已保留缩进。",
                    "Incomplete syntax. Indentation unchanged.",
                )
                .into(),
                cx,
            );
        }
        let text = state.text();
        let mut selections = state.selections();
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
        for (range, _) in &mut selections {
            *range = changes.map(range.start)..changes.map(range.end);
        }
        tab.editor
            .update(cx, |s, cx| changes.apply(s, selections, w, cx));
    }
}
