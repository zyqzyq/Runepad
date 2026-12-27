//! Collect only the enclosing Markdown containers. Columns here are bytes
//! within the ASCII marker prefix. All document offsets remain UTF-8 offsets.
use super::*;
use regex::Regex;
use std::sync::LazyLock;

static PREFIX: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"^( *)(?:(>)( ?)|([0-9]{1,9})([.)])( *)|([-+*])((?: {1,4}\[[xX ]\])?)( +))").ok()
});

pub(super) struct Layer {
    pub row: usize,
    pub start: usize,
    pub end: usize,
    pub content: usize,
    pub next: String,
    pub quote: bool,
    pub first: bool,
    pub second: bool,
    pub loose: bool,
    following: Vec<(Range<usize>, usize)>,
}

impl Layer {
    fn read(row: usize, col: usize, line: &str) -> Option<(Self, Option<usize>)> {
        let parts = PREFIX.as_ref()?.captures(line)?;
        let quote = parts.get(2).is_some();
        let number = parts.get(4).and_then(|m| m.as_str().parse::<usize>().ok());
        let (start, symbol, spaces) = if quote {
            (col + parts[1].len(), ">".to_owned(), parts[3].len())
        } else if let Some(n) = number {
            let pad = parts[6].len();
            (
                col,
                format!("{}{}{}", &parts[1], n + 1, &parts[5]),
                if pad >= 4 { pad - 4 } else { pad },
            )
        } else {
            let pad = parts[9].len();
            (
                col,
                format!(
                    "{}{}{}",
                    &parts[1],
                    &parts[7],
                    parts[8].replace(['x', 'X'], " ")
                ),
                if pad > 4 { pad - 4 } else { pad },
            )
        };
        let end = col + parts[0].len()
            - if quote {
                parts[3].len()
            } else if number.is_some() {
                parts[6].len()
            } else {
                parts[9].len()
            };
        Some((
            Self {
                row,
                start,
                end,
                content: end + spaces,
                next: symbol + &" ".repeat(spaces),
                quote,
                first: true,
                second: false,
                loose: false,
                following: Vec::new(),
            },
            number,
        ))
    }

    pub fn renumber(&self, changes: &mut edits::Changes, increase: bool) {
        for (range, number) in &self.following {
            let new = if increase { number + 1 } else { number - 1 };
            changes.push(range.clone(), new.to_string());
        }
    }
}

pub(super) fn blank(text: &Rope, row: usize) -> bool {
    text.slice_line(row)
        .chars()
        .all(|c| c.is_whitespace() || c == '>')
}

// Find where a nested marker may start on this continuation line. Indents
// can use different spellings for the same column on successive lines.
fn continuation_start(text: &Rope, parent: &Layer, line: &str) -> Option<usize> {
    let width = indentation::columns(text.slice_line(parent.row).chars().take(parent.content), 4);
    let mut column = 0;
    for (i, byte) in line.bytes().enumerate() {
        if column >= width {
            return Some(i);
        }
        match byte {
            b' ' | b'>' => column += 1,
            b'\t' => column += 4 - column % 4,
            _ => return None,
        }
    }
    None
}

// A list or quote can lazily continue onto an unmarked line, but not
// across an empty line without a fresh marker or indentation. Only skip
// the parser when we can prove that the entire paragraph is unmarked.
// Uncertain prefixes and long paragraphs keep the full syntax check.
fn possible_container(text: &Rope, row: usize) -> bool {
    for line in (0..=row).rev().take(32) {
        let first = text.chars_at(text.line_start_offset(line)).next();
        match first {
            None | Some('\n') => return false,
            Some('>' | '-' | '+' | '*' | '0'..='9' | '\u{feff}') => return true,
            Some(c) if c.is_whitespace() => return true,
            _ if line == 0 => return false,
            _ => {}
        }
    }
    true
}

pub(super) fn eligible(state: &EditorState, backspace: bool) -> bool {
    let text = state.text();
    let pos = state.cursor();
    let point = text.offset_to_point(pos);
    if point.column == 0 || text.len() >= LARGE {
        return false;
    }
    // Most Backspaces are in ordinary prose. Only whitespace and marker
    // suffixes can be handled by this command.
    if backspace
        && !text
            .chars_at(pos)
            .reversed()
            .next()
            .is_some_and(|c| matches!(c, ' ' | '\t' | '>' | '.' | ')'))
    {
        return false;
    }
    possible_container(text, point.row)
}

// As in syntax::Structure, hold just Kit's immutable tree. The highlighter
// and temporary input can be released as soon as the parse has finished.
pub(super) type Blocks = Box<dyn Fn(&Rope, usize, bool) -> Option<Vec<Layer>> + Send + Sync>;

pub(super) fn parse(text: &Rope, eof: bool) -> Option<Blocks> {
    let parser = if eof {
        // An empty final list item without LF is a Markdown ERROR node in
        // Tree-sitter. Terminate its line only in the temporary parse input.
        let mut snapshot = text.clone();
        snapshot.insert(text.len(), "\n");
        syntax::parse(BLOCKS, &snapshot, Duration::from_millis(50))?
    } else {
        syntax::parse(BLOCKS, text, Duration::from_millis(50))?
    };
    let tree = parser.tree()?.clone();
    Some(Box::new(move |text, pos, backspace| {
        let point = text.offset_to_point(pos);
        let line_start = pos - point.column;
        let mut current = tree
            .root_node()
            .descendant_for_byte_range(text.floor_char_boundary(pos - 1), pos);
        let mut layers = vec![];
        while let Some(node) = current {
            current = node.parent();
            match node.kind() {
                "fenced_code_block" | "indented_code_block" | "html_block" => return None,
                "list_item" | "block_quote" => (),
                _ => continue,
            }
            let mark = node.named_child(0)?;
            let at = mark.start_position();
            let end = text.line_end_offset(at.row);
            let line = text.slice(mark.start_byte()..end).to_string();
            let (mut layer, number) = Layer::read(at.row, at.column, &line)?;
            if point.column < layer.start {
                continue;
            }
            if !layer.quote {
                let prev = node.prev_named_sibling();
                layer.first = prev.is_none();
                layer.second = prev.is_some_and(|n| n.prev_named_sibling().is_none());
                if let Some(second) = node.parent()?.named_child(1) {
                    let row = second.start_position().row;
                    layer.loose = row > 0 && blank(text, row - 1);
                }
                if let Some(mut n) = number.filter(|_| !backspace && layers.len() < 2) {
                    let mut sibling = node.next_named_sibling();
                    while let Some(item) = sibling.filter(|v| v.kind() == "list_item") {
                        let Some(token) = item
                            .named_child(0)
                            .filter(|v| v.kind().starts_with("list_marker_"))
                        else {
                            break;
                        };
                        let end = token.end_byte().min(text.len());
                        let source = text.slice(token.start_byte()..end).to_string();
                        let trimmed = source.trim_start();
                        let digits = trimmed.bytes().take_while(u8::is_ascii_digit).count();
                        if trimmed[..digits].parse::<usize>().ok() != Some(n + 1) {
                            break;
                        }
                        n += 1;
                        let offset = token.start_byte() + source.len() - trimmed.len();
                        layer.following.push((offset..offset + digits, n));
                        sibling = item.next_named_sibling();
                    }
                }
            }
            layers.push(layer);
        }
        layers.reverse();
        // Lezer permits an empty, same-kind nested list marker to interrupt
        // its parent's paragraph. Tree-sitter may leave it inside the paragraph
        // or classify the dash as a setext underline. Only claim marker-only
        // lines inside a confirmed list, never code or ordinary prose.
        if let Some(parent) = layers.last()
            && !parent.quote
            && parent.row < point.row
        {
            let line = text
                .slice(line_start..text.line_end_offset(point.row))
                .to_string();
            // A lazy continuation can have prose where its parent normally
            // has indentation. Never consume that text as a nested prefix.
            if let Some(start) = continuation_start(text, parent, &line)
                && point.column > start
                && let Some(tail) = line.get(start..)
                && !tail.starts_with("    ")
                && let Some((child, number)) = Layer::read(point.row, start, tail)
                && !child.quote
                && parent
                    .next
                    .trim_start()
                    .starts_with(|c: char| c.is_ascii_digit())
                    == number.is_some()
                && line
                    .get(child.content..)
                    .is_some_and(|s| s.trim().is_empty())
            {
                layers.push(child);
            }
        }
        Some(layers)
    }))
}

#[cfg(test)]
mod tests {
    use super::{Rope, possible_container};
    use core::prelude::v1::test;

    #[test]
    fn only_skip_confirmed_plain_markdown_paragraphs() {
        for (text, row, possible) in [
            ("正文", 0, false),
            ("- list\n\n普通段落\ncontinued", 3, false),
            ("> quote\nlazy continuation", 1, true),
            ("1. item\ncontinued\nmore", 2, true),
            ("- item\n\n  second paragraph", 2, true),
            ("- item\n\n  - ", 2, true),
            ("~~~\n- code", 1, true),
        ] {
            assert_eq!(
                possible_container(&Rope::from(text), row),
                possible,
                "{text:?}"
            );
        }
        let lazy = Rope::from(format!("> quote\n{}", "text\n".repeat(64)));
        assert!(possible_container(&lazy, 64));
    }
}
