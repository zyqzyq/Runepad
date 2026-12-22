//! Use each opener's effective indentation, including changes from earlier
//! selected lines. Reparse before applying the transaction. Whitespace can
//! affect structure in Python and YAML and literal contents in any language.
use super::*;
use component::highlighter::SyntaxHighlighter;
use std::collections::BTreeMap;

pub(super) fn columns(chars: impl Iterator<Item = char>, width: usize) -> usize {
    chars.fold(0, |col, c| {
        if c == '\t' {
            col + width - col % width
        } else {
            col + c.len_utf16()
        }
    })
}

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
    let yaml = language == "yaml";
    let javascript = matches!(language, "javascript" | "typescript" | "tsx");
    'rows: for row in edits::selected_rows(text, selections) {
        let line = text.slice_line(row).to_string();
        let body = line.trim_start_matches([' ', '\t']);
        if line.is_empty() || (body.is_empty() && (python || yaml)) {
            continue;
        }
        let old = line.len() - body.len();
        if (python || yaml) && line[..old].contains('\t') {
            return None;
        }
        let start = text.line_start_offset(row);
        let at = start + old;
        let original = |line| {
            columns(
                text.slice_line(line)
                    .chars()
                    .take_while(|c| matches!(c, ' ' | '\t')),
                width,
            )
        };
        let base = |row| changed.get(&row).copied().unwrap_or_else(|| original(row));
        let mut node = root.descendant_for_byte_range(at, (at + 1).min(text.len()));
        let mut column = body.is_empty().then_some(0);
        while let Some(n) = node {
            let kind = n.kind();
            let first = n.start_position().row;
            // Never edit a literal's contents, including YAML folded and
            // literal blocks and Python docstrings and triple-quoted strings.
            if first < row
                && (kind.contains("string")
                    || kind.ends_with("scalar")
                    || kind.contains("comment")
                    || kind == "jsx_text")
            {
                continue 'rows;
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
                } else if yaml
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
                } else if javascript && kind == "switch_body" && first < row {
                    let levels = if body.starts_with('}') {
                        0
                    } else if n.first_child_for_byte(at).is_some_and(|item| {
                        item.start_byte() == at
                            && matches!(item.kind(), "switch_case" | "switch_default")
                    }) {
                        1
                    } else {
                        2
                    };
                    column = Some(base(first) + width * levels);
                } else if first < row
                    && let Some(open) = n.child(0)
                    && let Some(close) = n.child(n.child_count().saturating_sub(1))
                    && syntax::pair(open.kind(), close.kind())
                {
                    let closing = close.start_byte() == at;
                    let offset = if (python || javascript)
                        && let Some(item) = n.child(1)
                        && item.start_position().row == first
                        && item.kind() != "comment"
                    {
                        // Align hanging arguments to the first argument and
                        // their closing delimiter to the opening delimiter.
                        let limit = if closing {
                            open.start_byte()
                        } else {
                            item.start_byte()
                        };
                        let start = text.line_start_offset(first);
                        if limit - start > 8192 {
                            return None;
                        }
                        columns(text.slice(start..limit).chars(), width)
                            .saturating_sub(original(first))
                    } else if closing {
                        0
                    } else {
                        width
                    };
                    column = Some(base(first) + offset);
                } else if javascript
                    && first < row
                    && matches!(
                        kind,
                        "lexical_declaration"
                            | "variable_declaration"
                            | "return_statement"
                            | "throw_statement"
                            | "arrow_function"
                            | "expression_statement"
                            | "if_statement"
                            | "else_clause"
                            | "for_statement"
                            | "while_statement"
                            | "pair"
                    )
                {
                    let aligned = body.starts_with('{') || body.starts_with("else");
                    column = Some(base(first) + if aligned { 0 } else { width });
                }
            }
            node = n.parent();
        }
        if !python && !yaml {
            column.get_or_insert(0);
        }
        if let Some(target) = column.filter(|&n| n != old || line[..old].contains('\t')) {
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
                || (python && before.kind() == "block" && before.named_child_count() == 0)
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
