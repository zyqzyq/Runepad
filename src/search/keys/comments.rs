//! Comment ranges can span full lines. Only delimiters move the original
//! selections, whose order, direction and caret positions stay independent.
use super::*;
use crate::menus::CommentStyle;
use edits::Changes;
use engine::Map;

impl Workspace {
    pub(crate) fn transform_comments(
        &mut self,
        by_line: bool,
        style: CommentStyle,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        let editor = &self.tabs[self.layout.active].editor;
        let state = editor.read(cx);
        let mut selections = state.selections();
        let Some(changes) = toggle(state.text(), &mut selections, by_line, style) else {
            return self.warn(
                self.tr(
                    "选区含冲突的注释标记，已保留原文。",
                    "Conflicting comment delimiters. Text left unchanged.",
                )
                .into(),
                cx,
            );
        };
        editor.update(cx, |s, cx| changes.apply(s, selections, w, cx));
    }
}

fn toggle(
    text: &Rope,
    selections: &mut Selections,
    by_line: bool,
    style: CommentStyle,
) -> Option<Changes> {
    let mut ranges: Vec<_> = selections
        .iter()
        .map(|(range, _)| {
            if !by_line {
                return range.clone();
            }
            let (first, last) = rows(text, range);
            text.line_start_offset(first)..text.line_end_offset(last)
        })
        .collect();
    ranges.sort_unstable_by_key(|r| r.start);
    // Coalesce shared rows, keeping adjacent selections independent.
    ranges.dedup_by(|next, prev| {
        if next.start > prev.end {
            return false;
        }
        prev.end = prev.end.max(next.end);
        true
    });
    let mut map = Map::new(selections, matches!(style, CommentStyle::Line(_)));
    let changes = match style {
        CommentStyle::Line(marker) => line_comments(text, ranges, marker, &mut map),
        CommentStyle::Block(open, close) => {
            block_comments(text, ranges, by_line, open, close, &mut map)?
        }
    };
    map.finish(selections);
    Some(changes)
}

fn line_comments(text: &Rope, ranges: Vec<Range<usize>>, marker: &str, map: &mut Map) -> Changes {
    let groups: Vec<_> = ranges
        .into_iter()
        .map(|range| {
            let block = text.slice(range.clone()).to_string();
            let single = !block.contains('\n');
            (range, block, single)
        })
        .collect();
    let remove = groups.iter().all(|(_, block, single)| {
        block.split('\n').all(|line| {
            let body = line.trim_start();
            (!single && body.is_empty()) || body.starts_with(marker)
        })
    });
    let mut changes = Changes::default();
    for (range, block, single) in groups {
        // Align markers at the least indented nonblank row of each selection.
        let indent = block
            .split('\n')
            .filter(|line| !line.trim_start().is_empty())
            .map(|line| line.chars().take_while(|c| c.is_whitespace()).count())
            .min()
            .unwrap_or(usize::MAX);
        let mut out = String::new();
        let base = changes.map(range.start);
        let mut source = range.start;
        for line in block.split('\n') {
            if source != range.start {
                out.push('\n');
            }
            let body = line.trim_start();
            if body.is_empty() && !single {
                out.push_str(line);
            } else if remove {
                let rest = &body[marker.len()..];
                let rest = rest.strip_prefix(' ').unwrap_or(rest);
                let start = line.len() - body.len();
                out.push_str(&line[..start]);
                let at = base + out.len();
                map.track(source + start..source + line.len() - rest.len(), at..at);
                out.push_str(rest);
            } else {
                let start = line
                    .char_indices()
                    .nth(indent)
                    .map_or(line.len(), |(i, _)| i);
                out.push_str(&line[..start]);
                let at = base + out.len();
                out.push_str(marker);
                out.push(' ');
                map.track(source + start..source + start, at..base + out.len());
                out.push_str(&line[start..]);
            }
            source += line.len() + 1;
        }
        if out != block {
            changes.push(range, out);
        }
    }
    changes
}

fn block_comments(
    text: &Rope,
    ranges: Vec<Range<usize>>,
    by_line: bool,
    open: &str,
    close: &str,
    map: &mut Map,
) -> Option<Changes> {
    let prefix = format!("{open} ");
    let suffix = format!(" {close}");
    let mut changes = Changes::default();
    let mut previous = 0;
    let mut edit = |range: Range<usize>, value: &str| {
        if range.start < previous {
            return None;
        }
        previous = range.end;
        let start = changes.map(range.start);
        map.track(range.clone(), start..start + value.len());
        changes.push(range, value.to_owned());
        Some(())
    };
    for range in ranges {
        let block = text.slice(range.clone()).to_string();
        let inner = if by_line { block.trim_start() } else { &block };
        let start = range.end - inner.len();
        if let Some(body) = inner.strip_prefix(open).and_then(|s| s.strip_suffix(close)) {
            if body.contains(close) || body.contains(open) {
                return None;
            }
            let left = start + open.len() + usize::from(body.starts_with(' '));
            let right = range.end - close.len() - usize::from(body.ends_with(' '));
            edit(start..left, "")?;
            edit(right.max(left)..range.end, "")?;
        } else if inner.contains(close)
            || inner.contains(open)
            || (open == "<!--" && inner.contains("--"))
        {
            return None;
        } else if !by_line
            && text
                .chars_at(start)
                .reversed()
                .take(prefix.len())
                .eq(prefix.chars().rev())
            && text
                .chars_at(range.end)
                .take(suffix.len())
                .eq(suffix.chars())
        {
            // The preceding toggle left just the body selected.
            edit(start - prefix.len()..start, "")?;
            edit(range.end..range.end + suffix.len(), "")?;
        } else {
            edit(start..start, &prefix)?;
            edit(range.end..range.end, &suffix)?;
        }
    }
    Some(changes)
}

#[cfg(test)]
mod tests {
    use super::{CommentStyle::*, Rope, toggle};

    #[test]
    fn comment_roundtrip() {
        for style in [
            Line("//"),
            Line("#"),
            Block("/*", "*/"),
            Block("<!--", "-->"),
        ] {
            for doc in ["", "  中文", "  空白\n\t第二行\n", "fn main() {}"] {
                let text = Rope::from(doc);
                let mut selections = vec![(0..doc.len(), false)];
                let commented = toggle(&text, &mut selections, true, style)
                    .unwrap()
                    .preview(&text)
                    .unwrap();
                let restored = toggle(&commented, &mut selections, true, style)
                    .unwrap()
                    .preview(&commented)
                    .unwrap();
                assert_eq!(restored.to_string(), doc);
                assert_eq!(selections, vec![(0..doc.len(), false)]);
            }
        }
    }

    #[test]
    fn refuses_conflicting_block_delimiters() {
        for (doc, style) in [
            ("/* a */ b /* c */", Block("/*", "*/")),
            ("a --> b", Block("<!--", "-->")),
        ] {
            assert!(
                toggle(
                    &Rope::from(doc),
                    &mut vec![(0..doc.len(), false)],
                    true,
                    style
                )
                .is_none()
            );
        }
    }
}
