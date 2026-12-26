//! CodeMirror compares NFKD text, lowercasing after decomposition. The editor
//! and every returned range still refer to the original UTF-8, never a
//! normalized copy. Require both ends to fall on source character boundaries
//! so every previewed or selected match can also be replaced safely.
use super::{Capture, Error, Operation, Options, Source};
use std::collections::VecDeque;
use unicode_normalization::UnicodeNormalization;

pub(super) fn matches<'a>(
    source: &'a Source,
    needle: &str,
    options: Options,
    op: Operation,
) -> impl Iterator<Item = Result<Capture<'a>, Error>> + 'a {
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
    let overlap = matches!(op, Operation::Prev | Operation::Next | Operation::Replace);
    let mut offsets = VecDeque::with_capacity(pattern.len());
    let mut n = 0;
    let mut units = Vec::new();
    source.text.char_indices().filter_map(move |(start, ch)| {
        units.clear();
        normalize(ch, options.case, &mut units);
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
            if !aligned || ix + 1 != units.len() {
                // Keep the KMP suffix. For example, the first "ii" in
                // "ﬁii" starts inside the ligature, the second is valid.
                continue;
            }
            let range = from..start + ch.len_utf8();
            if options.word && !source.whole_word(options.words, &range) {
                continue;
            }
            if !overlap {
                n = 0;
            }
            return Some(Ok(Capture::Literal(range)));
        }
        None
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
