//! Count individual CJK letters and word starts in other scripts. Each
//! contribution depends on at most the two preceding Unicode scalars.
use gpui_kit::component::input::{InputEditsEvent, Rope};
use unicode_normalization::char::is_combining_mark;

#[derive(Default)]
pub(super) struct Counter {
    // One shared immutable rope, not a second mutable buffer.
    previous: Option<Rope>,
    pending: Option<usize>,
}

impl Counter {
    pub(super) fn previous(&self) -> Option<&Rope> {
        self.previous.as_ref()
    }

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

#[derive(Default)]
enum Tail {
    #[default]
    Break,
    Word,
    // A single connector following a letter or digit, as in don't or file_id.
    Joined,
}

impl Tail {
    fn push(&mut self, ch: char) -> usize {
        let mut start = false;
        *self = match ch {
            _ if ch.is_ascii_alphanumeric() => {
                start = matches!(self, Self::Break);
                Self::Word
            }
            '\'' | '_' | '’' if matches!(self, Self::Word) => Self::Joined,
            // Fast paths for frequent separators and common CJK letters.
            '\0'..='\x7f' | '。' | '、' | '！' | '？' | '，' | '：' | '；' => Self::Break,
            '\u{4e00}'..='\u{9fff}'
            | '\u{3041}'..='\u{3096}'
            | '\u{30a1}'..='\u{30fa}'
            | '\u{ac00}'..='\u{d7a3}' => {
                start = true;
                Self::Break
            }
            _ if is_combining_mark(ch) => match self {
                Self::Word => Self::Joined,
                _ => Self::Break,
            },
            _ if ch.is_alphanumeric() => {
                // Other Han, kana, Bopomofo, Hangul. Checking alphanumeric
                // first keeps punctuation within these blocks out of the count.
                let single = matches!(ch as u32,
                    0x1100..=0x11ff | 0x3005..=0x3007 | 0x3040..=0x31ff |
                    0x3400..=0x4dbf | 0xa960..=0xa97f | 0xac00..=0xd7ff |
                    0xf900..=0xfaff | 0xff66..=0xff9d | 0xffa0..=0xffdc |
                    0x1aff0..=0x1b16f | 0x20000..=0x3347f
                );
                start = single || matches!(self, Self::Break);
                if single { Self::Break } else { Self::Word }
            }
            _ => Self::Break,
        };
        usize::from(start)
    }
}

fn measure(text: &Rope, start: usize, end: usize) -> Option<usize> {
    let changed = text.try_slice(start..end).ok()?;
    let mut left = text.chars_at(start);
    let last = left.prev();
    let mut tail = Tail::default();
    // Reconstruct the incoming state. The first two following characters
    // can also gain or lose a start when a connector touches this edit.
    for ch in left.prev().into_iter().chain(last) {
        tail.push(ch);
    }
    let right = text.chars_at(end).take(2);
    Some(changed.chars().chain(right).map(|ch| tail.push(ch)).sum())
}

pub(super) fn full(text: &Rope) -> usize {
    let mut tail = Tail::default();
    let mut words = 0;
    for chunk in text.chunks() {
        for ch in chunk.chars() {
            words += tail.push(ch);
        }
    }
    words
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixed_writing_counts_cjk_letters_and_other_words() {
        for (text, expected) in [
            ("", 0),
            (" \t\n，。· — … ! ' _ 📝", 0),
            ("今天用Runepad写Rust代码。", 8),
            ("ＡＢ１２カナ・かな한글𠀀", 8),
            ("café cafe\u{301}s don't I’ll snake_case 2026", 6),
            ("abc,def\n123\t文言文", 6),
            ("a__b 'test' c_字d", 6),
        ] {
            assert_eq!(full(&Rope::from(text)), expected, "{text}");
        }
    }

    #[test]
    fn incremental_results_match_full_scan_at_every_unicode_boundary() {
        let text = "单词🌲abc  中\t \n二\u{a0}三\u{3000}四\u{feff}a\u{85}b_c'de\u{301}f";
        let old = Rope::from(text);
        let count = full(&old);
        assert_eq!(count, 9);
        let boundaries = || text.char_indices().map(|(i, _)| i).chain([text.len()]);
        for start in boundaries() {
            for end in boundaries().filter(|&end| end >= start) {
                for insert in [
                    "",
                    " ",
                    "🚀",
                    "\n中 文",
                    "a\tb",
                    "'",
                    "e\u{301}",
                    "_x",
                    "カ한",
                ] {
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
                    assert_eq!(n, Some(full(&after)), "{start}..{end} ⇐ {insert:?}");
                }
            }
        }
    }

    #[test]
    fn long_words_and_cross_chunk_connectors_stay_local() {
        let old = Rope::from("a".repeat(1024 * 1024));
        let offset = old.chunks().next().unwrap().len();
        let mut after = old.clone();
        after.insert(offset, "中_");
        assert_eq!(full(&old), 1);
        assert_eq!(full(&after), 3);
        let mut budget = "中_".len();
        assert_eq!(
            updated(
                1,
                &old,
                &after,
                offset,
                offset,
                offset + "中_".len(),
                &mut budget
            ),
            Some(3)
        );
        assert_eq!(budget, 0);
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
