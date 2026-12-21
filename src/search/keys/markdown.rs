//! The old Markdown language package installed an editor keymap and a
//! paste handler. Only claim a keystroke when the parser confirms its context.
use super::*;
use regex::Regex;
use std::sync::LazyLock;

static MARKER: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(
        r"^((?: {0,3}>[ \t]?)*)([ \t]*)(?:([-+*]|[0-9]{1,9}[.)])([ \t]+)(?:\[[ xX]\]([ \t]+))?)?",
    )
    .ok()
});

impl Workspace {
    pub(super) fn markdown_marker(&self, backspace: bool, w: &mut Window, cx: &mut Cx) {
        let editor = &self.tabs[self.layout.active].editor;
        let state = editor.read(cx);
        if state.language_name() != "markdown"
            || !editor.focus_handle(cx).is_focused(w)
            || self.composing(cx)
            || !state.selected_range().is_empty()
            || state.selections().len() != 1
        {
            return;
        }
        let text = state.text();
        let pos = state.cursor();
        let row = text.offset_to_point(pos).row;
        let start = text.line_start_offset(row);
        let end = text.line_end_offset(row);
        // Marker matching never needs to materialize an arbitrarily long line.
        let limit = text.floor_char_boundary(end.min(start + 512));
        let line = text.slice(start..limit).to_string();
        let Some(re) = MARKER.as_ref() else { return };
        let Some(prefix) = re.captures(&line) else {
            return;
        };
        let marker = prefix.get(3);
        let quotes = &prefix[1];
        let Some(mark) = marker.map(|m| m.start()).or_else(|| quotes.rfind('>')) else {
            return;
        };
        let at = start + mark;
        let after = start + prefix[0].len();
        if pos < after || (backspace && pos != after) || (limit < end && after == limit) {
            return;
        }
        let Some(parser) = syntax::parsed(state) else {
            return;
        };
        let Some(mut node) = parser
            .tree()
            .and_then(|tree| tree.root_node().descendant_for_byte_range(at, at + 1))
        else {
            return;
        };
        while !node.kind().starts_with("list_marker_") && node.kind() != "block_quote_marker" {
            let Some(parent) = node.parent() else { return };
            node = parent;
        }
        let mut changes = edits::Changes::default();
        let caret = if backspace || (marker.is_some() && after == end) {
            let from = start + if marker.is_some() { quotes.len() } else { mark };
            changes.push(from..pos, String::new());
            from
        } else {
            let mut continuation = quotes.to_owned();
            let mut ordered = None;
            if let Some(m) = marker {
                continuation.push_str(&prefix[2]);
                let token = m.as_str();
                if token.len() > 1 {
                    let (num, sep) = token.split_at(token.len() - 1);
                    let Ok(n) = num.parse::<usize>() else { return };
                    ordered = Some((n + 1, sep));
                    continuation.push_str(&(n + 1).to_string());
                    continuation.push_str(sep);
                } else {
                    continuation.push_str(token);
                }
                continuation.push_str(&prefix[4]);
                if let Some(padding) = prefix.get(5) {
                    continuation.push_str("[ ]");
                    continuation.push_str(padding.as_str());
                }
            } else if !continuation.ends_with([' ', '\t']) {
                continuation.push(' ');
            }
            let trailing = text
                .chars_at(pos)
                .reversed()
                .take(pos - start)
                .take_while(|c| matches!(c, ' ' | '\t'))
                .count();
            let from = pos - trailing;
            changes.push(from..pos, format!("\n{continuation}"));
            // Only renumber a consecutive run of direct siblings. An
            // explicitly different number or delimiter starts a new run.
            if let Some((mut next, sep)) = ordered {
                let mut sibling = node.parent().and_then(|p| p.next_named_sibling());
                while let Some(item) = sibling.filter(|n| n.kind() == "list_item") {
                    let Some(mark) = item
                        .named_child(0)
                        .filter(|n| n.kind().starts_with("list_marker_"))
                    else {
                        break;
                    };
                    let token = text.slice(mark.byte_range()).to_string();
                    let digits = next.to_string();
                    if token.trim() != format!("{digits}{sep}") {
                        break;
                    }
                    let pos = mark.start_byte() + (token.len() - token.trim_start().len());
                    next += 1;
                    changes.push(pos..pos + digits.len(), next.to_string());
                    sibling = item.next_named_sibling();
                }
            }
            from + 1 + continuation.len()
        };
        cx.stop_propagation();
        editor.update(cx, |s, cx| {
            changes.apply(s, vec![(caret..caret, false)], w, cx)
        });
    }

    pub(super) fn markdown_link(&self, w: &mut Window, cx: &mut Cx) {
        let editor = &self.tabs[self.layout.active].editor;
        let state = editor.read(cx);
        if state.language_name() != "markdown" || state.selections().len() != 1 {
            return;
        }
        let Some(mut link) = cx.read_from_clipboard().and_then(|c| c.text()) else {
            return;
        };
        if link.starts_with("www.") {
            link.insert_str(0, "https://");
        }
        if !["https://", "http://", "mailto:", "xmpp:"]
            .iter()
            .any(|s| link.starts_with(s))
            || link.contains(char::is_whitespace)
            || url::Url::parse(&link).is_err()
        {
            return;
        }
        let range = state.selected_range();
        let Some(parser) = syntax::parsed(state) else {
            return;
        };
        let Some(node) = parser.tree().and_then(|tree| {
            tree.root_node()
                .descendant_for_byte_range(range.start, range.end)
        }) else {
            return;
        };
        // The block tree exposes inline regions, not their inner formatting.
        // Prefer normal paste where the selection may cross markup.
        if node.kind() != "inline"
            || state
                .text()
                .slice(node.byte_range())
                .chars()
                .any(|c| matches!(c, '[' | ']' | '<' | '>' | '\x60' | '*' | '\\' | '\n'))
        {
            return;
        }
        let value = format!("[{}]({link})", state.selected_text());
        cx.stop_propagation();
        editor.update(cx, |s, cx| {
            s.replace(value, w, cx);
            s.set_selected_range(range.start + 1..range.end + 1, cx);
        });
    }
}
