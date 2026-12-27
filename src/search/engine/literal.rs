//! CodeMirror compares NFKD text, lowercasing after decomposition. The editor
//! and every returned range still refer to the original UTF-8, never a
//! normalized copy. Require both ends to fall on source character boundaries
//! so every previewed or selected match can also be replaced safely.
use super::{Error, Operation, Options, Source};
use std::{collections::VecDeque, ops::Range};
use unicode_normalization::UnicodeNormalization;

pub(super) fn ranges<'a, I: Iterator<Item = char>>(
    source: &'a Source<'a>,
    chars: I,
    needle: &str,
    options: Options,
    op: Operation,
) -> impl Iterator<Item = Result<Range<usize>, Error>> + use<'a, I> {
    let overlap = matches!(op, Operation::Prev | Operation::Next | Operation::Replace);
    let mut left = source.left;
    let right = source.right;
    // Apply the same per-scalar normalization on both sides. Lowercasing
    // a whole query can introduce context-dependent forms (Greek sigma).
    let mut pattern = Vec::new();
    for ch in needle.chars() {
        normalize(ch, options.case, &mut pattern);
    }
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
    let mut chars = chars.peekable();
    let mut end = 0;
    let mut offsets = VecDeque::with_capacity(pattern.len());
    let mut n = 0;
    let mut consumed = 0usize;
    let mut units = Vec::new();
    std::iter::from_fn(move || {
        loop {
            // Check input, not just hits. An obsolete search with no matches
            // should not scan the remainder of a large snapshot.
            if consumed.is_multiple_of(4096) && (source.cancelled)() {
                return Some(Err(Error::Cancelled));
            }
            let ch = chars.next()?;
            consumed += 1;
            let start = end;
            end += ch.len_utf8();
            let can_start = !options.word || options.words.boundary(left, Some(ch));
            left = Some(ch);
            units.clear();
            normalize(ch, options.case, &mut units);
            for (ix, &unit) in units.iter().enumerate() {
                if offsets.len() == pattern.len() {
                    offsets.pop_front();
                }
                offsets.push_back((start, ix == 0 && can_start));
                while n > 0 && pattern[n] != unit {
                    n = prefix[n - 1];
                }
                n += usize::from(*pattern.get(n)? == unit);
                if n != pattern.len() {
                    continue;
                }
                n = prefix[n - 1];
                let (from, aligned) = *offsets.front()?;
                if !aligned || ix + 1 != units.len() {
                    // Keep the KMP suffix. For example, the first "ii" in
                    // "ﬁii" starts inside the ligature, the second is valid.
                    continue;
                }
                if options.word
                    && !options
                        .words
                        .boundary(Some(ch), chars.peek().copied().or(right))
                {
                    continue;
                }
                if !overlap {
                    n = 0;
                }
                return Some(Ok(from..end));
            }
        }
    })
}

fn normalize(ch: char, case: bool, units: &mut Vec<char>) {
    if ch.is_ascii() {
        units.push(if case { ch } else { ch.to_ascii_lowercase() });
    } else if case {
        units.extend(ch.nfkd());
    } else {
        units.extend(ch.nfkd().flat_map(char::to_lowercase));
    }
}
