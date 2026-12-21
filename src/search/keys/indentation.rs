//! Indentation carries meaning in Python and YAML. Reparse the candidate
//! before changing the editor, even for a single selected line.
use super::*;
use component::highlighter::SyntaxHighlighter;
use std::collections::BTreeMap;

pub(super) fn checked(
    language: &str,
    text: &Rope,
    parser: &SyntaxHighlighter,
    selections: &Selections,
    width: usize,
) -> Option<edits::Changes> {
    let root = parser.tree()?.root_node();
    let mut changed = BTreeMap::new();
    let mut edits = edits::Changes::default();
    let mut inserted = 0;
    let python = language == "python";
    for row in edits::selected_rows(text, selections) {
        let line = text.slice_line(row).to_string();
        let body = line.trim_start_matches([' ', '\t']);
        if body.is_empty() {
            continue;
        }
        let old = line.len() - body.len();
        if line[..old].contains('\t') {
            return None;
        }
        let start = text.line_start_offset(row);
        let at = start + old;
        let original = |line| {
            text.slice_line(line)
                .chars()
                .take_while(|c| *c == ' ')
                .count()
        };
        let base = |row| changed.get(&row).copied().unwrap_or_else(|| original(row));
        let mut node = root.descendant_for_byte_range(at, at + 1);
        let mut column = None;
        while let Some(n) = node {
            let kind = n.kind();
            let first = n.start_position().row;
            // Never edit a literal's contents, including YAML folded and
            // literal blocks and Python docstrings and triple-quoted strings.
            if first < row && (kind.contains("string") || kind.ends_with("scalar")) {
                column = None;
                break;
            }
            if column.is_none() {
                if python && kind == "block" {
                    column = Some(base(n.parent()?.start_position().row) + width);
                } else if python
                    && kind == "comment"
                    && let Some(block) = n.next_named_sibling()
                    && block.kind() == "block"
                {
                    column = Some(base(block.parent()?.start_position().row) + width);
                } else if !python
                    && kind == "block_sequence"
                    && let Some(pair) = n.parent().and_then(|p| p.parent())
                    && pair.kind() == "block_mapping_pair"
                    && pair.start_position().row < first
                {
                    // A mapping may have an indentless sequence value.
                    // Preserve relative indentation within each item.
                    let parent = pair.start_position();
                    column = Some(
                        base(parent.row)
                            + parent.column.saturating_sub(original(parent.row))
                            + old.saturating_sub(n.start_position().column),
                    );
                } else if first < row
                    && let Some(open) = n.child(0)
                    && let Some(close) = n.child(n.child_count().saturating_sub(1))
                    && syntax::pair(open.kind(), close.kind())
                {
                    let mut indent = base(first);
                    if close.start_byte() > at {
                        indent += if python
                            && n.child(1)
                                .is_some_and(|item| item.start_position().row == first)
                        {
                            // A Python argument following its opener on the
                            // same row establishes a hanging alignment column.
                            let distance = text.offset_to_offset_utf16(open.end_byte())
                                - text.offset_to_offset_utf16(text.line_start_offset(first));
                            distance.saturating_sub(original(first))
                        } else {
                            width
                        };
                    }
                    column = Some(indent);
                }
            }
            node = n.parent();
        }
        if let Some(target) = column.filter(|&n| n != old) {
            inserted += target;
            if target > 2048 || inserted > 4 * LARGE {
                return None;
            }
            changed.insert(row, target);
            edits.push(start..at, " ".repeat(target));
        }
    }
    if let Some(candidate) = edits.preview(text) {
        let mut check = SyntaxHighlighter::new(language);
        if !check.update(None, &candidate, Some(Duration::from_millis(50))) {
            return None;
        }
        let after = check.tree()?.root_node();
        if after.has_error() {
            return None;
        }
        // Compare both shapes and leaf tokens. Checking only parse success
        // would allow dedenting the last statement out of a Python suite.
        let (mut a, mut b) = (root.walk(), after.walk());
        loop {
            let (before, after) = (a.node(), b.node());
            if before.kind_id() != after.kind_id()
                || before.child_count() != after.child_count()
                || before.start_position().row != after.start_position().row
                || before.end_position().row != after.end_position().row
                || (before.kind() == "block" && before.named_child_count() == 0)
                || (before.child_count() == 0
                    && text.slice(before.byte_range()) != candidate.slice(after.byte_range()))
            {
                return None;
            }
            if a.goto_first_child() {
                b.goto_first_child();
                continue;
            }
            while !a.goto_next_sibling() {
                if !a.goto_parent() {
                    return Some(edits);
                }
                b.goto_parent();
            }
            b.goto_next_sibling();
        }
    }
    Some(edits)
}
