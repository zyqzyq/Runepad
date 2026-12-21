//! Maintain whitespace-delimited word starts. Each edit can change the
//! characters in its range and the first character immediately to its right.
use gpui_kit::component::input::{InputEditsEvent, Rope};

#[derive(Default)]
pub(super) struct Counter {
    // One shared immutable rope, not a second mutable buffer.
    previous: Option<Rope>,
    pending: Option<usize>,
}

impl Counter {
    pub(super) fn record(&mut self, event: &InputEditsEvent, words: Option<usize>) {
        self.pending = None;
        let edits = event.edits();
        if edits.is_empty() || edits.len() > 256 {
            return;
        }
        let (Some(mut previous), Some(mut count)) = (self.previous.as_ref(), words) else {
            return;
        };
        // Kit emits whole-document replacements on IME commit. Keep those
        // and very large paste/replace-all operations off the UI thread.
        let mut budget = 64 * 1024;
        for (edit, after) in edits {
            let Some(next) = updated(
                count,
                previous,
                after,
                edit.start_byte,
                edit.old_end_byte,
                edit.new_end_byte,
                &mut budget,
            ) else {
                return;
            };
            count = next;
            previous = after;
        }
        self.pending = Some(count);
        self.previous = Some(previous.clone());
    }

    // Kit emits the immutable batch immediately before InputEvent::Change.
    // A missing batch (including a silent reload) requires a new baseline.
    pub(super) fn take(&mut self, live: &Rope) -> Option<usize> {
        if let Some(count) = self.pending.take() {
            return Some(count);
        }
        self.previous = Some(live.clone());
        None
    }
}

fn updated(
    count: usize,
    before: &Rope,
    after: &Rope,
    start: usize,
    old_end: usize,
    new_end: usize,
    budget: &mut usize,
) -> Option<usize> {
    if before.len().checked_sub(old_end)? != after.len().checked_sub(new_end)? {
        return None;
    }
    *budget = budget
        .checked_sub(old_end.checked_sub(start)?)?
        .checked_sub(new_end.checked_sub(start)?)?;
    let removed = measure(before, start, old_end)?;
    let added = measure(after, start, new_end)?;
    count.checked_sub(removed)?.checked_add(added)
}

// Match JavaScript \s used by the previous editor, including U+FEFF
// (zero width no-break space) and excluding U+0085 (next line).
fn space(ch: char) -> bool {
    ch == '\u{feff}' || (ch != '\u{85}' && ch.is_whitespace())
}

fn starts(chars: impl Iterator<Item = char>, mut prior_space: bool) -> usize {
    chars
        .filter(|&ch| {
            let next = space(ch);
            let start = prior_space && !next;
            prior_space = next;
            start
        })
        .count()
}

fn measure(text: &Rope, start: usize, end: usize) -> Option<usize> {
    let changed = text.try_slice(start..end).ok()?;
    let prior_space = text.chars_at(start).prev().is_none_or(space);
    let right = text.chars_at(end).next();
    Some(starts(changed.chars().chain(right), prior_space))
}

pub(super) fn full(text: &Rope) -> usize {
    starts(text.chars(), true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn incremental_results_match_full_scan_at_every_unicode_boundary() {
        let text = "单词🌲abc  中\t \n二\u{a0}三\u{3000}四\u{feff}a\u{85}b";
        let old = Rope::from(text);
        let count = full(&old);
        assert_eq!(count, 6);
        let boundaries = || text.char_indices().map(|(i, _)| i).chain([text.len()]);
        for start in boundaries() {
            for end in boundaries().filter(|&end| end >= start) {
                for insert in ["", " ", "🚀", "\n中 文", "a\tb"] {
                    let mut after = old.clone();
                    after.remove(start..end);
                    after.insert(start, insert);
                    let mut budget = usize::MAX;
                    let n = updated(
                        count,
                        &old,
                        &after,
                        start,
                        end,
                        start + insert.len(),
                        &mut budget,
                    );
                    assert_eq!(n, Some(full(&after)));
                }
            }
        }
    }

    #[test]
    fn disjoint_edits_commit_and_undo_use_successive_snapshots() {
        let before = Rope::from("ab cd");
        let first = Rope::from("ab c d");
        let second = Rope::from("a b c d");
        let ime = Rope::from("中文📝 b c d");
        let mut count = full(&before);
        let mut budget = 128;
        for (a, b, from, old, new) in [
            (&before, &first, 4, 4, 5),
            (&first, &second, 1, 1, 2),
            (&second, &ime, 0, second.len(), ime.len()),
            (&ime, &second, 0, ime.len(), second.len()),
            (&second, &first, 1, 2, 1),
            (&first, &before, 4, 5, 4),
        ] {
            count = updated(count, a, b, from, old, new, &mut budget).unwrap();
            assert_eq!(count, full(b));
        }
    }

    #[test]
    fn avoids_large_invalid_and_missing_edits() {
        let text = Rope::from("草稿");
        let mut budget = 5;
        assert_eq!(updated(1, &text, &text, 0, 6, 6, &mut budget), None);
        assert_eq!(updated(1, &text, &text, 1, 1, 1, &mut budget), None);
        assert_eq!(updated(1, &text, &text, 0, 1, 2, &mut budget), None);
        assert_eq!(Counter::default().take(&text), None);
    }
}
