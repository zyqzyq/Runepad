//! Collect only the enclosing Markdown containers. Columns here are bytes
//! within the ASCII marker prefix. All document offsets remain UTF-8 offsets.
use super::*;
use regex::Regex;
use std::sync::LazyLock;

const RUN_CHECK: usize = 64;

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

    pub(super) fn large_run(&self, pos: usize) -> bool {
        self.following.len() >= RUN_CHECK
            || self
                .following
                .last()
                .is_some_and(|(range, _)| range.end.saturating_sub(pos) >= 64 * 1024)
    }

    pub(super) fn renumber(
        &self,
        changes: &mut edits::Changes,
        increase: bool,
        stopped: &dyn Fn() -> bool,
    ) -> Option<()> {
        for (i, (range, number)) in self.following.iter().enumerate() {
            if i.is_multiple_of(RUN_CHECK) && stopped() {
                return None;
            }
            let new = if increase { number + 1 } else { number - 1 };
            changes.push(range.clone(), new.to_string());
        }
        Some(())
    }
}

pub(super) fn blank(text: &Rope, row: usize) -> bool {
    text.slice_line(row)
        .chars()
        .all(|c| c.is_whitespace() || c == '>')
}

fn needs_numbering(text: &Rope, row: usize, children: &[Layer]) -> bool {
    match children {
        // The innermost parsed item may also gain a synthetic empty child.
        [] => true,
        // plan() only renumbers a parent when leaving an empty list item.
        [child] if !child.quote && child.row == row => {
            let start = text.line_start_offset(row) + child.content;
            let end = text.line_end_offset(row);
            start <= end
                && text.is_char_boundary(start)
                && text.slice(start..end).chars().all(char::is_whitespace)
        }
        _ => false,
    }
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

// Only on a cold keypress, inspect line starts beyond the observer's 32-row
// lookback. Drop runs of plain, unindented prose at the document edges.
// Keep the separating blank lines and *all* potential block syntax, even
// distant fences, HTML, front matter, loose lists and numbered siblings.
// A fixed window around the caret cannot establish those boundaries.
fn cold_window(text: &Rope, pos: usize, deadline: Instant) -> Option<Range<usize>> {
    let mut span = 0..text.len();
    let mut plain_prefix = true;
    let mut candidate = false;
    let mut at = 0;
    let mut line_start = true;
    for chunk in text.chunks() {
        if Instant::now() >= deadline {
            return None;
        }
        // The editor normally uses LF. Do not infer any boundaries when
        // the block grammar might also see a bare CR as a line break.
        if chunk.contains('\r') {
            return Some(0..text.len());
        }
        for part in chunk.split_inclusive('\n') {
            if line_start {
                if at > pos && !candidate {
                    return None;
                }
                let first = part.chars().next()?;
                if first == '\n' {
                    if at < pos {
                        candidate = false;
                        if plain_prefix {
                            // Leave a leading LF so "---" and "+++" cannot
                            // become document metadata after trimming.
                            span.start = at;
                        }
                    } else {
                        span.end = span.end.min(at + 1);
                    }
                } else if !first.is_alphabetic() {
                    plain_prefix = false;
                    span.end = text.len();
                    if at < pos {
                        candidate = true;
                    }
                }
            }
            at += part.len();
            line_start = part.ends_with('\n');
        }
    }
    candidate.then_some(span)
}

pub(super) fn cold(
    text: &Rope,
    pos: usize,
    backspace: bool,
    deadline: Instant,
) -> Option<Vec<Layer>> {
    let span = if text.len() >= PREPARE_MIN {
        cold_window(text, pos, deadline)?
    } else {
        0..text.len()
    };
    let window;
    let input = if span.len() == text.len() {
        text
    } else {
        window = Rope::from(text.slice(span.clone()));
        &window
    };
    let budget = deadline.checked_duration_since(Instant::now())?;
    let blocks = parse(input, pos == text.len(), budget)?;
    let mut levels = blocks(input, pos - span.start, backspace, &|| {
        Instant::now() >= deadline
    })?;
    if span.start != 0 {
        let rows = text.offset_to_point(span.start).row;
        for layer in &mut levels {
            layer.row += rows;
            for (range, _) in &mut layer.following {
                range.start += span.start;
                range.end += span.start;
            }
        }
    }
    Some(levels)
}

// As in syntax::Structure, hold just Kit's immutable tree. The highlighter
// and temporary input can be released as soon as the parse has finished.
pub(super) type Blocks =
    Box<dyn Fn(&Rope, usize, bool, &dyn Fn() -> bool) -> Option<Vec<Layer>> + Send + Sync>;

pub(super) fn parse(text: &Rope, eof: bool, budget: Duration) -> Option<Blocks> {
    let parser = if eof {
        // An empty final list item without LF is a Markdown ERROR node in
        // Tree-sitter. Terminate its line only in the temporary parse input.
        let mut snapshot = text.clone();
        snapshot.insert(text.len(), "\n");
        syntax::parse(BLOCKS, &snapshot, budget)?
    } else {
        syntax::parse(BLOCKS, text, budget)?
    };
    let tree = parser.tree()?.clone();
    Some(Box::new(move |text, pos, backspace, stopped| {
        // Enter may traverse this revision while a worker prepares the
        // same run. Tree-sitter requires a shallow copy per traversal.
        let tree = tree.clone();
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
            let line: Cow<'_, str> = text.slice(mark.start_byte()..end).into();
            let (mut layer, number) = Layer::read(at.row, at.column, &line)?;
            if point.column < layer.start {
                continue;
            }
            if !layer.quote {
                let prev = node.prev_named_sibling();
                layer.first = prev.is_none();
                layer.second = prev.is_some_and(|n| n.prev_named_sibling().is_none());
                let list = node.parent()?;
                if let Some(second) = list.named_child(1) {
                    let row = second.start_position().row;
                    layer.loose = row > 0 && blank(text, row - 1);
                }
                if let Some(mut n) =
                    number.filter(|_| !backspace && needs_numbering(text, point.row, &layers))
                {
                    // Keep a cursor on this list. Repeated next_named_sibling
                    // calls rediscover the parent and scan from its start.
                    let mut cursor = list.walk();
                    cursor.goto_first_child_for_byte(node.start_byte())?;
                    if cursor.node() != node {
                        return None;
                    }
                    while cursor.goto_next_sibling() {
                        if layer.following.len() >= RUN_CHECK
                            && layer.following.len().is_multiple_of(RUN_CHECK)
                            && stopped()
                        {
                            return None;
                        }
                        let item = cursor.node();
                        if !item.is_named() {
                            continue;
                        }
                        if item.kind() != "list_item" {
                            break;
                        }
                        let Some(token) = item
                            .named_child(0)
                            .filter(|v| v.kind().starts_with("list_marker_"))
                        else {
                            break;
                        };
                        let end = token.end_byte().min(text.len());
                        let source: Cow<'_, str> = text.slice(token.start_byte()..end).into();
                        let trimmed = source.trim_start();
                        let digits = trimmed.bytes().take_while(u8::is_ascii_digit).count();
                        if trimmed[..digits].parse::<usize>().ok() != Some(n + 1) {
                            break;
                        }
                        n += 1;
                        let offset = token.start_byte() + source.len() - trimmed.len();
                        layer.following.push((offset..offset + digits, n));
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
            let line: Cow<'_, str> = text
                .slice(line_start..text.line_end_offset(point.row))
                .into();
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
    use super::{Layer, Rope, cold_window, needs_numbering, possible_container};
    use core::prelude::v1::test;
    use std::time::{Duration, Instant};

    #[test]
    fn outer_numbering_only_for_empty_list_children_on_the_caret_line() {
        let text = Rope::from("1. 上层\n   - 中文\n   - \u{3000}\n2. 下一项");
        let (mut child, _) = Layer::read(1, 3, "- 中文").unwrap();
        let check = |row, child: &Layer| needs_numbering(&text, row, std::slice::from_ref(child));
        assert!(!check(1, &child));
        assert!(!check(2, &child)); // Continuation of an earlier item.
        child.row = 2;
        assert!(check(2, &child)); // Whitespace ends before the next item.
        child.quote = true;
        assert!(!check(2, &child));
        child.quote = false;
        child.content += 1;
        assert!(!check(2, &child)); // Inside a UTF-8 scalar.
        child.content += 10;
        assert!(!check(2, &child)); // Outside the current line.
        assert!(needs_numbering(&text, 2, &[])); // Synthetic child still possible.
    }

    #[test]
    fn cold_window_only_trims_prose_and_keeps_all_numbered_siblings() {
        let prose = format!("正文{}\n", " > 字".repeat(6000));
        let list = "\n1. 甲\n\n2. 乙\n\n";
        let text = Rope::from(format!("{prose}{list}{prose}"));
        let caret = prose.len() + "\n1. 甲".len();
        let deadline = Instant::now() + Duration::from_secs(30);
        assert_eq!(
            cold_window(&text, caret, deadline),
            Some(prose.len()..prose.len() + list.len())
        );
        assert_eq!(cold_window(&text, caret, Instant::now()), None);

        let plain = Rope::from("普通段落\n".repeat(4096));
        assert_eq!(cold_window(&plain, plain.len() - 1, deadline), None);
        let lazy = Rope::from(format!("> 引用\n{plain}"));
        assert_eq!(
            cold_window(&lazy, lazy.len() - 1, deadline),
            Some(0..lazy.len())
        );
    }

    #[test]
    fn cold_window_keeps_distant_fences_html_and_front_matter() {
        let prose = "正文\n".repeat(1200);
        for (opening, closing) in [
            ("~~~", "~~~"),
            ("   ```md", "```"),
            ("<pre>", "</pre>"),
            ("---", "---"),
            ("+++", "+++"),
        ] {
            let prefix = format!("{opening}\n{prose}\n- code");
            let text = Rope::from(format!("{prefix}\n\n{prose}{closing}\n"));
            let deadline = Instant::now() + Duration::from_secs(30);
            assert_eq!(
                cold_window(&text, prefix.len(), deadline),
                Some(0..text.len()),
                "{opening}"
            );
        }
    }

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
