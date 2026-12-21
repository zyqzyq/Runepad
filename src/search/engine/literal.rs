//! CodeMirror compares NFKD text, lowercasing after decomposition. The editor
//! and every returned range still refer to the original UTF-8, never a
//! normalized copy. A match inside a decomposed character can be selected
//! and highlighted, but must not replace any part of that character.
use super::{Capture, Error, Operation, Options, whole_word};
use std::collections::VecDeque;
use unicode_normalization::UnicodeNormalization;

pub(super) fn matches<'a>(
    text: &'a str,
    needle: &str,
    options: Options,
    op: Operation,
) -> impl Iterator<Item = Result<Capture<'a>, Error>> + 'a {
    let normalized = needle.nfkd().collect::<String>();
    let pattern: Vec<_> = if options.case {
        normalized
    } else {
        normalized.to_lowercase()
    }
    .chars()
    .collect();
    // KMP prefix links let reverse navigation include overlaps. Only keep the
    // last pattern-length source offsets, even in a multi-megabyte document.
    let mut prefix = vec![0; pattern.len()];
    for i in 1..pattern.len() {
        let mut n = prefix[i - 1];
        while n > 0 && pattern[n] != pattern[i] {
            n = prefix[n - 1];
        }
        prefix[i] = n + usize::from(pattern[n] == pattern[i]);
    }
    let overlap = matches!(op, Operation::Prev | Operation::Next | Operation::Replace);
    let mut offsets = VecDeque::with_capacity(pattern.len());
    let mut n = 0;
    let mut units = Vec::new();
    text.char_indices().filter_map(move |(start, ch)| {
        units.clear();
        if ch.is_ascii() {
            units.push(if options.case {
                ch
            } else {
                ch.to_ascii_lowercase()
            });
        } else if options.case {
            units.extend(ch.nfkd());
        } else {
            units.extend(ch.nfkd().flat_map(char::to_lowercase));
        }
        for (ix, &unit) in units.iter().enumerate() {
            if offsets.len() == pattern.len() {
                offsets.pop_front();
            }
            offsets.push_back((start, ix == 0));
            while n > 0 && pattern[n] != unit {
                n = prefix[n - 1];
            }
            n += usize::from(*pattern.get(n)? == unit);
            if n != pattern.len() {
                continue;
            }
            n = prefix[n - 1];
            let (from, aligned) = *offsets.front()?;
            let range = from..start + ch.len_utf8();
            if options.word && !whole_word(text, &range) {
                continue;
            }
            let precise = aligned && ix + 1 == units.len();
            if !overlap || !precise {
                n = 0;
            }
            // As in SearchCursor, return at most one hit per source code point.
            return Some(Ok(Capture::Literal(range, precise)));
        }
        None
    })
}
