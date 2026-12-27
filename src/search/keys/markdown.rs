//! The old Markdown language package installed an editor keymap and a
//! paste handler. Only claim a keystroke when the parser confirms its context.
use super::*;
use component::highlighter::{LanguageConfig, LanguageRegistry, SyntaxHighlighter};
use std::sync::{Once, OnceLock};
mod context;
#[cfg(all(test, feature = "ui-tests"))]
mod tests;
use context::Layer;

const BLOCKS: &str = "runepad-markdown-blocks";
const PREPARE_MIN: usize = 32 * 1024;
const PAUSE: Duration = Duration::from_millis(160);

// Marker commands use the Markdown block grammar, never highlighting or
// injections. Avoid parsing every inline span and fenced language again.
pub(super) fn register() {
    static REGISTER: Once = Once::new();
    REGISTER.call_once(|| {
        let registry = LanguageRegistry::singleton();
        if let Some(grammar) = registry.language("markdown").and_then(|c| c.language) {
            registry.register(
                BLOCKS,
                &LanguageConfig::new(BLOCKS, grammar, vec![], "", "", ""),
            );
        }
    });
}

// The tab owns its jobs. A background parser can only publish to that exact
// job's cell, even when the same tab is reactivated at the same revision.
struct Job {
    result: Arc<OnceLock<Option<context::Blocks>>>,
    _task: Task<()>,
}

pub(super) struct Cache {
    revision: u64,
    len: usize,
    // EOF needs a virtual LF for empty final list items. Keep that tree
    // separate so moving back into the document never changes its syntax.
    jobs: [Option<Job>; 2],
}

impl Commands {
    pub(crate) fn clear_markdown(&mut self) {
        self.markdown = None;
    }

    fn markdown_job(&self, revision: u64, len: usize, eof: bool) -> Option<&Job> {
        let cache = self.markdown.as_ref()?;
        if cache.revision != revision || cache.len != len {
            return None;
        }
        cache.jobs[usize::from(eof)].as_ref()
    }
}

impl Workspace {
    pub(crate) fn prepare_markdown(&mut self, cx: &mut Cx) {
        let Some(tab) = self.tabs.get_mut(self.layout.active) else {
            return;
        };
        let state = tab.editor.read(cx);
        let len = state.text().len();
        if !(PREPARE_MIN..LARGE).contains(&len)
            || state.language_name() != "markdown"
            || state.is_composing()
        {
            tab.commands.clear_markdown();
            return;
        }
        let revision = tab.revision;
        let eof = state.cursor() == len;
        if tab.commands.markdown_job(revision, len, eof).is_some()
            || !state.selected_range().is_empty()
            || !context::eligible(state, false)
        {
            return;
        }
        let cache = &mut tab.commands.markdown;
        if cache
            .as_ref()
            .is_some_and(|c| c.revision != revision || c.len != len)
        {
            *cache = None;
        }
        let cache = cache.get_or_insert_with(|| {
            Box::new(Cache {
                revision,
                len,
                jobs: [None, None],
            })
        });
        let text = state.text().clone();
        let result = Arc::new(OnceLock::new());
        let owner = Arc::downgrade(&result);
        let pause = cx.background_executor().timer(PAUSE);
        let task = cx.background_spawn(async move {
            pause.await;
            if owner.strong_count() == 0 {
                return;
            }
            let blocks = context::parse(&text, eof);
            if let Some(slot) = owner.upgrade() {
                let _ = slot.set(blocks);
            }
        });
        cache.jobs[usize::from(eof)] = Some(Job {
            result,
            _task: task,
        });
    }

    pub(super) fn markdown_marker(&self, backspace: bool, w: &mut Window, cx: &mut Cx) {
        let tab = &self.tabs[self.layout.active];
        let editor = &tab.editor;
        let state = editor.read(cx);
        if state.language_name() != "markdown"
            || !editor.focus_handle(cx).is_focused(w)
            || self.composing(cx)
            || !state.selected_range().is_empty()
            || state.selections().len() != 1
            || !context::eligible(state, backspace)
        {
            return;
        }
        let text = state.text();
        let pos = state.cursor();
        let eof = pos == text.len();
        let ready = tab
            .commands
            .markdown_job(tab.revision, text.len(), eof)
            .and_then(|job| job.result.get());
        // Never wait on a background job. For a cold keypress resolve the
        // same grammar synchronously within the existing command budget.
        let cold;
        let blocks = match ready {
            Some(Some(blocks)) => blocks,
            Some(None) => return,
            None => {
                cold = context::parse(text, eof);
                let Some(blocks) = &cold else { return };
                blocks
            }
        };
        let Some(levels) = blocks(text, pos, backspace) else {
            return;
        };
        let mut changes = edits::Changes::default();
        let Some(caret) = plan(state, backspace, &levels, &mut changes) else {
            return;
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
        if plain_label(state, &range) != Some(true) {
            return;
        }
        let reversed = state.is_selection_reversed();
        let value = format!("[{}]({link})", state.selected_text());
        cx.stop_propagation();
        editor.update(cx, |s, cx| {
            s.replace(value, w, cx);
            s.set_selected_range_with_direction(range.start + 1..range.end + 1, reversed, cx);
        });
    }
}

// In a nested list, continuation columns are spaces except where a quote
// marker has to be carried forward. Empty separator lines omit final padding.
fn padding(parents: &[Layer], width: usize, prefix: &[u8]) -> String {
    if parents.is_empty() {
        return String::new();
    }
    let mut quotes = parents.iter().filter(|p| p.quote).peekable();
    let mut value = String::with_capacity(width);
    // Marker positions in the parser are bytes. A tab before a child
    // marker advances to the next CommonMark tab stop, even if the editor
    // preference for code indentation is two or eight spaces.
    for col in 0..width {
        if quotes.next_if(|q| q.start == col).is_some() {
            value.push('>');
        } else if prefix.get(col) == Some(&b'\t') {
            value.push_str(&"    "[value.len() % 4..]);
        } else {
            value.push(' ');
        }
    }
    value
}

fn plan(
    state: &EditorState,
    backspace: bool,
    levels: &[Layer],
    changes: &mut edits::Changes,
) -> Option<usize> {
    let (current, parents) = levels.split_last()?;
    let text = state.text();
    let pos = state.cursor();
    let point = text.offset_to_point(pos);
    let row = point.row;
    let start = pos - point.column;
    let line = text.slice_line(row).to_string();
    let continued = !current.quote && current.row < row;
    if point.column < current.end {
        return None;
    }
    if backspace {
        let stop = current.end + usize::from(current.content > current.end);
        if point.column > stop && line.get(stop..point.column)?.trim().is_empty() {
            changes.push(start + stop..pos, String::new());
            return Some(start + stop);
        }
        if point.column != stop || current.start >= stop {
            return None;
        }
        let marker = line.get(current.start..point.column)?;
        if (continued && !marker.trim().is_empty()) || (current.quote && marker.trim() != ">") {
            return None;
        }
        let from = start + current.start;
        if !current.quote && !continued && !current.first {
            changes.push(
                from..start + current.content,
                " ".repeat(current.content - current.start),
            );
            return Some(start + current.content);
        }
        changes.push(from..pos, String::new());
        return Some(from);
    }
    // Only expand tabs *before* the innermost marker. For a continuation
    // or separator, the marker itself contributes its original width.
    let prefix = |layer: &Layer| &line.as_bytes()[..layer.start.min(line.len())];
    let separator = || {
        parents.last().map_or_else(String::new, |parent| {
            padding(parents, parent.end, prefix(parent))
        })
    };
    let empty = line
        .get(current.content..)
        .is_some_and(|s| s.trim().is_empty());
    if !current.quote && !continued && empty {
        // An empty second item first turns a tight list into a loose one.
        // Another Enter, or an empty later item, exits just the inner list.
        if current.second && row > 0 && !context::blank(text, row - 1) {
            let value = format!("{}\n", separator());
            let caret = pos + value.len();
            changes.push(start..start, value);
            return Some(caret);
        }
        let (from, value) = match parents.last() {
            None => (0, String::new()),
            Some(p) if p.quote => (p.content, String::new()),
            Some(p) => (p.start, p.next.clone()),
        };
        if from > point.column || !line.is_char_boundary(from) {
            return None;
        }
        let caret = start + from + value.len();
        changes.push(start + from..pos, value);
        current.renumber(changes, false);
        if let Some(p) = parents.last() {
            p.renumber(changes, true)
        }
        return Some(caret);
    }
    if current.quote && empty && row > 0 && line.get(current.start..)?.trim() == ">" {
        let previous = text.slice_line(row - 1).to_string();
        if previous
            .get(current.start..)
            .is_some_and(|s| s.trim_end() == ">")
        {
            changes.push(
                text.line_start_offset(row - 1) + current.start..start - 1,
                String::new(),
            );
            changes.push(
                start + current.start..text.line_end_offset(row),
                String::new(),
            );
            return Some(changes.map(pos));
        }
    }
    let mut insert = String::from("\n");
    if current.loose {
        insert.push_str(&separator());
        insert.push('\n');
    }
    if continued {
        if line.trim().is_empty() {
            return None;
        }
        let prefix_len = line
            .bytes()
            .take_while(|b| b.is_ascii_whitespace() || b.is_ascii_digit() || b".)-+*>".contains(b))
            .count();
        if prefix_len >= current.content {
            insert.push_str(&padding(levels, current.content, prefix(current)));
        }
    } else {
        insert.push_str(&padding(parents, current.start, prefix(current)));
        insert.push_str(&current.next);
    }
    let from = start + line.get(..point.column)?.trim_end().len();
    let caret = from + insert.len();
    changes.push(from..pos, insert);
    current.renumber(changes, true);
    Some(caret)
}

fn plain_label(state: &EditorState, selection: &Range<usize>) -> Option<bool> {
    let parser = syntax::parsed(state)?;
    let region = parser
        .tree()?
        .root_node()
        .descendant_for_byte_range(selection.start, selection.end)?;
    if region.kind() != "inline" {
        return Some(false);
    }
    // A quote/list continuation prefix inside a selection is block markup.
    if region.named_children(&mut region.walk()).any(|child| {
        child.kind() == "block_continuation"
            && child.start_byte() < selection.end
            && child.end_byte() > selection.start
    }) {
        return Some(false);
    }
    let range = selection.start - region.start_byte()..selection.end - region.start_byte();
    let text = Rope::from(state.text().slice(region.byte_range()));
    let mut inline = SyntaxHighlighter::new("markdown_inline");
    if !inline.update(None, &text, Some(Duration::from_millis(50))) {
        return None;
    }
    let mut parent = inline.tree()?.root_node();
    // Formatting elsewhere in this same paragraph is irrelevant. Follow
    // enclosing emphasis but reject labels crossing a delimiter or nested
    // in a link, code span, HTML, image, escape or other inline construct.
    'scan: loop {
        let mut cursor = parent.walk();
        for child in parent.named_children(&mut cursor) {
            if child.end_byte() < range.start || child.start_byte() > range.end {
                continue;
            }
            if matches!(child.kind(), "emphasis" | "strong_emphasis")
                && child.start_byte() < range.start
                && child.end_byte() > range.end
            {
                parent = child;
                continue 'scan;
            }
            return Some(false);
        }
        return Some(true);
    }
}
