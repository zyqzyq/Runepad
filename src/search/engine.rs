//! Compute a single editor transaction on a read-only snapshot. Literal and
//! regex navigation use the same UTF-8 ranges, including when the panel is shut.
mod literal;
mod pattern;
mod positions;
use super::Rope;
pub(super) use positions::Map;
use std::ops::Range;

// Matchers use local offsets, but selections, bookmarks and returned ranges
// are document-relative. Literal navigation can stream the requested slice.
pub(super) struct Source<'a> {
    rope: &'a Rope,
    span: Range<usize>,
    left: Option<char>,
    right: Option<char>,
    cancelled: &'a dyn Fn() -> bool,
}

impl<'a> Source<'a> {
    pub(super) fn slice(rope: &'a Rope, span: Range<usize>) -> Self {
        Self {
            rope,
            left: rope.chars_at(span.start).prev(),
            right: rope.chars_at(span.end).next(),
            span,
            cancelled: &|| false,
        }
    }

    pub(super) fn with_cancel(mut self, cancelled: &'a dyn Fn() -> bool) -> Self {
        self.cancelled = cancelled;
        self
    }

    fn check(&self) -> Result<(), Error> {
        if (self.cancelled)() {
            return Err(Error::Cancelled);
        }
        Ok(())
    }

    pub(super) fn preview_literals(
        &self,
        query: &str,
        options: Options,
        mut visit: impl FnMut(Range<usize>) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let slice = self.rope.slice(self.span.clone());
        for range in literal::ranges(
            self,
            slice.chars(),
            &unquote(query),
            options,
            Operation::Preview,
        ) {
            let r = range?;
            visit(self.span.start + r.start..self.span.start + r.end)?;
        }
        Ok(())
    }

    // A selection can start or end in the middle of a word.
    fn whole_word(&self, text: &str, words: WordRules, range: &Range<usize>) -> bool {
        range.is_empty()
            || (words.whole_word(text, range)
                && (range.start != 0 || words.boundary(self.left, text.chars().next()))
                && (range.end != text.len()
                    || words.boundary(text.chars().next_back(), self.right)))
    }
}

#[derive(Default, Clone, Copy, PartialEq)]
pub(super) struct Options {
    pub regex: bool,
    pub case: bool,
    pub word: bool,
    pub words: WordRules,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Operation {
    Prev,
    Next,
    Select,
    Replace,
    ReplaceAll,
    Preview,
}

#[derive(Debug, PartialEq)]
pub(super) enum Outcome {
    Select(Vec<Range<usize>>),
    Replace(Range<usize>, String),
    ReplaceAll(String, usize),
}

pub(super) const MAX_SELECTIONS: usize = 1024;
pub(super) const MAX_PATTERN: usize = 8192;
pub(super) const MAX_MATCHES: usize = 200_000;
const MAX_OUTPUT: usize = 32 * 1024 * 1024;

#[derive(Debug)]
pub(super) enum Error {
    Cancelled,
    Pattern(String),
    Group,
    Output,
    Selections,
    Matches,
}

// Preserve the compact field's escape syntax. Pasted blocks and literal
// tabs already contain their separators; decoding backslashes as well
// would corrupt paths such as C:\new\tools inside the pasted text.
pub(super) fn unquote(raw: &str) -> String {
    if raw.contains(['\r', '\n', '\t']) {
        return normalize_breaks(raw).into_owned();
    }
    let mut chars = raw.chars();
    let mut result = String::new();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some('n') => result.push('\n'),
                Some('r') => result.push('\r'),
                Some('t') => result.push('\t'),
                Some('\\') | None => result.push('\\'),
                Some(c) => {
                    result.push('\\');
                    result.push(c);
                }
            }
        } else {
            result.push(ch);
        }
    }
    if result.contains('\r') {
        normalize_breaks(&result).into_owned()
    } else {
        result
    }
}

fn normalize_breaks(raw: &str) -> std::borrow::Cow<'_, str> {
    if raw.contains('\r') {
        std::borrow::Cow::Owned(raw.replace("\r\n", "\n").replace('\r', "\n"))
    } else {
        std::borrow::Cow::Borrowed(raw)
    }
}

enum Capture<'a> {
    Literal(Range<usize>),
    Linear(regex::Captures<'a>),
    Extended(fancy_regex::Captures<'a, str>),
}

impl Capture<'_> {
    fn range(&self, index: usize) -> Option<Range<usize>> {
        match self {
            Self::Literal(range) => (index == 0).then(|| range.clone()),
            Self::Linear(cap) => cap.get(index).map(|m| m.range()),
            Self::Extended(cap) => cap.get(index).map(|m| m.range()),
        }
    }
}

#[derive(Debug)]
enum Part<'a> {
    Text(&'a str),
    Group(usize),
    Numbered(usize),
}

// Parse once and validate every group *before* editing. CodeMirror uses the
// longest valid decimal prefix ($1h, $12), $& for the entire match and $$.
// CodeMirror leaves $0, unknown numeric groups and $name as literal text.
// Retain explicit GPUI braced references, with preflight group validation.
fn parts<'a>(mut raw: &'a str, names: &[Option<&str>]) -> Result<Vec<Part<'a>>, Error> {
    let mut result = vec![];
    while let Some((before, tail)) = raw.split_once('$') {
        if result.len() >= 65_536 {
            return Err(Error::Output);
        }
        if !before.is_empty() {
            result.push(Part::Text(before));
        }
        raw = tail;
        let part = if let Some(rest) = raw.strip_prefix('$') {
            raw = rest;
            Part::Text("$")
        } else if let Some(rest) = raw.strip_prefix('&') {
            raw = rest;
            Part::Group(0)
        } else if raw.starts_with(|c: char| c.is_ascii_digit()) {
            let mut index = 0;
            let mut consumed = 0;
            for digit in raw.bytes().take_while(u8::is_ascii_digit) {
                let next = index * 10 + (digit - b'0') as usize;
                if next >= names.len() {
                    break;
                }
                index = next;
                consumed += 1;
            }
            if index == 0 {
                result.push(Part::Text("$"));
                continue;
            }
            raw = &raw[consumed..];
            Part::Numbered(index)
        } else {
            let Some(braced) = raw.strip_prefix('{') else {
                result.push(Part::Text("$"));
                continue;
            };
            let (name, rest) = braced.split_once('}').ok_or(Error::Group)?;
            raw = rest;
            let index = name
                .parse::<usize>()
                .ok()
                .filter(|&n| n < names.len())
                .or_else(|| names.iter().position(|n| *n == Some(name)))
                .ok_or(Error::Group)?;
            Part::Group(index)
        };
        result.push(part);
    }
    if !raw.is_empty() {
        result.push(Part::Text(raw));
    }
    Ok(result)
}

fn append(out: &mut String, part: &str) -> Result<(), Error> {
    if part.len() > MAX_OUTPUT.saturating_sub(out.len()) {
        return Err(Error::Output);
    }
    out.push_str(part);
    Ok(())
}

// Replace All visits non-overlapping matches in order. Keep a forward cursor
// for the gaps so dense literal hits need neither a flattened source nor a
// fresh tree lookup per match. Regex already has the contiguous slice.
fn copy_gaps<'a>(
    source: &'a Source<'_>,
    contiguous: Option<&'a str>,
) -> impl FnMut(&mut String, Range<usize>) -> Result<(), Error> + 'a {
    let mut chunks = source.rope.slice(source.span.clone()).chunks();
    let mut chunk = "";
    let mut offset = 0;
    move |output, gap| {
        if let Some(text) = contiguous {
            return append(output, &text[gap]);
        }
        let mut at = gap.start;
        while at < gap.end {
            if at >= offset + chunk.len() {
                source.check()?;
                offset += chunk.len();
                chunk = chunks.next().ok_or(Error::Output)?;
                continue;
            }
            let end = gap.end.min(offset + chunk.len());
            append(output, &chunk[at - offset..end - offset])?;
            at = end;
        }
        Ok(())
    }
}

fn expand(
    out: &mut String,
    text: &str,
    cap: &Capture<'_>,
    parts: &[Part<'_>],
) -> Result<(), Error> {
    for part in parts {
        let value = match part {
            Part::Text(literal) => literal,
            Part::Group(i) => cap.range(*i).and_then(|r| text.get(r)).unwrap_or(""),
            // The two pinned CodeMirror versions concatenate the numbered
            // capture with the unused suffix. An unmatched alternative is
            // JavaScript undefined. Braced GPUI references keep empty text.
            Part::Numbered(i) => cap
                .range(*i)
                .and_then(|r| text.get(r))
                .unwrap_or("undefined"),
        };
        append(out, value)?;
    }
    Ok(())
}

pub(super) fn word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

// CodeMirror's JavaScript language adds '$' to the editor word characters.
// This affects whole-word filtering and selection, never the regex \w or \b.
#[derive(Default, Clone, Copy, PartialEq)]
pub(super) enum WordRules {
    #[default]
    Standard,
    JavaScript,
}

impl WordRules {
    pub(super) fn for_language(name: &str) -> Self {
        match name {
            "javascript" | "typescript" | "tsx" => Self::JavaScript,
            _ => Self::Standard,
        }
    }

    pub(super) fn contains(self, c: char) -> bool {
        word_char(c) || (self == Self::JavaScript && c == '$')
    }

    pub(super) fn boundary(self, before: Option<char>, after: Option<char>) -> bool {
        !before.is_some_and(|c| self.contains(c)) || !after.is_some_and(|c| self.contains(c))
    }

    // Only reject a boundary that actually splits a word. A dash between
    // two words and a zero-width regex match are both valid.
    pub(super) fn whole_word(self, text: &str, range: &Range<usize>) -> bool {
        range.is_empty()
            || [range.start, range.end]
                .into_iter()
                .all(|at| self.boundary(text[..at].chars().next_back(), text[at..].chars().next()))
    }
}

// CodeMirror searches a bounded prefix for Previous, and starts the
// next search at the caret. Keep the context before the start position
// for lookbehind. A replacement itself always checks the full source.
fn navigation<'a>(
    text: &'a str,
    start: usize,
    op: Operation,
    mut find: impl FnMut(&'a str, usize) -> Result<Option<Capture<'a>>, Error> + 'a,
) -> impl Iterator<Item = Result<Capture<'a>, Error>> + 'a {
    let mut prefix = op == Operation::Prev && start != 0;
    let mut at = if prefix { 0 } else { start };
    let mut wrapped = start == 0;
    let mut last_end = None;
    std::iter::from_fn(move || {
        loop {
            let source = if prefix { &text[..start] } else { text };
            let result = if at <= source.len() {
                find(source, at)
            } else {
                Ok(None)
            };
            let cap = match result {
                Err(e) => return Some(Err(e)),
                Ok(Some(cap)) => cap,
                Ok(None) if !wrapped => {
                    prefix = !prefix;
                    at = if prefix { 0 } else { start };
                    wrapped = true;
                    last_end = None;
                    continue;
                }
                Ok(None) => return None,
            };
            let range = cap.range(0)?;
            // A zero-width assertion can appear only because the prefix
            // ends at the caret. It must never authorize an insertion.
            if prefix && op == Operation::Replace && range.start == start {
                return None;
            }
            if range.is_empty() {
                at = if range.end == source.len() {
                    source.len() + 1
                } else {
                    source.ceil_char_boundary(range.end + 1)
                };
                if last_end == Some(range.start) {
                    continue;
                }
            } else {
                at = range.end;
            }
            last_end = Some(range.end);
            return Some(Ok(cap));
        }
    })
}

#[cfg(test)]
fn run(
    text: &str,
    query: &str,
    replacement: &str,
    cursor: Range<usize>,
    op: Operation,
    options: Options,
) -> Result<Option<Outcome>, Error> {
    run_mapped(
        &Source::slice(&Rope::from(text), 0..text.len()),
        query,
        replacement,
        &mut [(cursor, false)],
        &mut [],
        op,
        options,
    )
}

pub(super) fn run_mapped(
    source: &Source<'_>,
    query: &str,
    replacement: &str,
    selections: &mut [(Range<usize>, bool)],
    anchors: &mut [(Range<usize>, bool)],
    op: Operation,
    options: Options,
) -> Result<Option<Outcome>, Error> {
    source.check()?;
    let base = source.span.start;
    let cursor = selections.first().map_or(0..0, |(r, _)| r.clone());
    if query.is_empty() {
        return Ok(None);
    }
    if query.len() > MAX_PATTERN {
        return Err(Error::Pattern("8192 bytes".into()));
    }
    let slice = source.rope.slice(source.span.clone());
    let mut contiguous = String::new();
    // Regex assertions require their complete source.
    if options.regex {
        contiguous.reserve(source.span.len());
        for chunk in slice.chunks() {
            source.check()?;
            contiguous.push_str(chunk);
        }
    }
    let text = contiguous.as_str();
    let normalized;
    let linear;
    let extended;
    let names: Vec<_>;
    let matches: Box<dyn Iterator<Item = Result<Capture<'_>, Error>> + '_>;
    if !options.regex {
        names = Vec::new();
        matches = Box::new(
            literal::ranges(source, slice.chars(), &unquote(query), options, op)
                .map(|r| r.map(Capture::Literal)),
        );
    } else {
        normalized = normalize_breaks(query);
        let query = normalized.as_ref();
        let separators = text.contains(['\r', '\u{2028}', '\u{2029}']);
        // A scoped (?i:...) can enable case folding even with Match Case on.
        let folded = (!options.case || query.contains("(?")) && text.contains(['ſ', 'K']);
        let seek = match op {
            Operation::Prev | Operation::Replace => Some(cursor.start),
            Operation::Next => Some(cursor.end),
            _ => None,
        }
        .map(|at| {
            // Past the scope, wrap forward to its start. Clamping to its end
            // would try a zero-width match there before the first real hit.
            let offset = at.saturating_sub(base);
            if offset > text.len() && op != Operation::Prev {
                0
            } else {
                offset.min(text.len())
            }
        });
        source.check()?;
        let mut groups = pattern::GroupNames::default();
        let pattern = pattern::translate(query, false, separators, folded, &mut groups);
        match regex::RegexBuilder::new(&pattern)
            .multi_line(true)
            .case_insensitive(!options.case)
            .size_limit(2 << 20)
            .build()
        {
            Ok(re) => {
                linear = re;
                names = linear
                    .capture_names()
                    .map(|n| n.map(|name| groups.original(name)))
                    .collect();
                matches = if let Some(start) = seek {
                    Box::new(navigation(text, start, op, |text, at| {
                        source.check()?;
                        Ok(linear.captures_at(text, at).map(Capture::Linear))
                    }))
                } else {
                    Box::new(linear.captures_iter(text).map(|c| Ok(Capture::Linear(c))))
                };
            }
            // Only take the backtracking path for lookarounds or backreferences.
            Err(_)
                if (["(?=", "(?!", "(?<=", "(?<!", "\\k<"]
                    .iter()
                    .any(|s| pattern.contains(s))
                    || pattern
                        .as_bytes()
                        .windows(2)
                        .any(|w| w[0] == b'\\' && w[1].is_ascii_digit())) =>
            {
                extended = fancy_regex::RegexBuilder::new(&format!(
                    "(?m){}",
                    pattern::translate(query, true, separators, folded, &mut groups)
                ))
                .case_insensitive(!options.case)
                .backtrack_limit(500_000)
                .max_prog_size(100_000)
                .delegate_size_limit(2 << 20)
                .delegate_dfa_size_limit(2 << 20)
                .build()
                .map_err(|e| Error::Pattern(e.to_string()))?;
                names = extended
                    .capture_names()
                    .map(|n| n.map(|name| groups.original(name)))
                    .collect();
                matches = if let Some(start) = seek {
                    Box::new(navigation(text, start, op, |text, at| {
                        source.check()?;
                        extended
                            .captures_from_pos(text, at)
                            .map(|c| c.map(Capture::Extended))
                            .map_err(|e| Error::Pattern(e.to_string()))
                    }))
                } else {
                    Box::new(extended.captures_iter(text).map(|cap| {
                        cap.map(Capture::Extended)
                            .map_err(|e| Error::Pattern(e.to_string()))
                    }))
                };
            }
            Err(err) => return Err(Error::Pattern(err.to_string())),
        }
    }

    source.check()?;
    let replacement = if matches!(op, Operation::Replace | Operation::ReplaceAll) {
        if replacement.len() > MAX_OUTPUT {
            return Err(Error::Output);
        }
        unquote(replacement)
    } else {
        String::new()
    };
    let template = if options.regex && matches!(op, Operation::Replace | Operation::ReplaceAll) {
        parts(&replacement, &names)?
    } else {
        vec![Part::Text(&replacement)]
    };
    let mut selected = Vec::new();
    let mut positions = (op == Operation::ReplaceAll).then(|| Map::new(selections, false));
    let mut bookmarks = (!anchors.is_empty()).then(|| Map::new(anchors, true));
    let mut output = String::new();
    let mut copy_gap = copy_gaps(source, options.regex.then_some(text));
    let mut last = 0;
    let mut total = 0;
    let mut first = None;
    let mut candidate = None;

    for cap in matches {
        let cap = cap?;
        let Some(local) = cap.range(0) else { continue };
        if options.regex {
            // Do not split a pattern at arbitrary byte boundaries. Check
            // between captures, including those rejected by word filtering.
            source.check()?;
            if options.word && !source.whole_word(text, options.words, &local) {
                continue;
            }
        }
        let range = base + local.start..base + local.end;
        total += 1;
        if total > MAX_MATCHES && (options.regex || op == Operation::Preview) {
            return Err(Error::Matches);
        }
        match op {
            Operation::Preview => selected.push(range),
            Operation::Select => {
                if total > MAX_SELECTIONS {
                    return Err(Error::Selections);
                }
                selected.push(range);
            }
            Operation::ReplaceAll => {
                copy_gap(&mut output, last..local.start)?;
                let start = base + output.len();
                expand(&mut output, text, &cap, &template)?;
                if let Some(map) = &mut positions {
                    map.track(range.clone(), start..base + output.len());
                }
                if let Some(map) = &mut bookmarks {
                    map.track(range, start..base + output.len());
                }
                last = local.end;
            }
            Operation::Prev => {
                if candidate.is_some() && range.end > cursor.start {
                    break;
                }
                if range.end <= cursor.start && range != cursor {
                    candidate = Some(range.clone());
                }
                first = Some(range);
            }
            Operation::Next | Operation::Replace => {
                if op == Operation::Replace && range == cursor {
                    expand(&mut output, text, &cap, &template)?;
                    return Ok(Some(Outcome::Replace(cursor, output)));
                }
                let start = if op == Operation::Replace {
                    cursor.start
                } else {
                    cursor.end
                };
                if range.start >= start && range != cursor {
                    return Ok(Some(Outcome::Select(vec![range])));
                }
                first.get_or_insert(range);
            }
        }
    }
    source.check()?;
    if total == 0 {
        return Ok(None);
    }
    Ok(match op {
        Operation::Preview | Operation::Select => Some(Outcome::Select(selected)),
        Operation::ReplaceAll => {
            copy_gap(&mut output, last..source.span.len())?;
            if let Some(map) = positions {
                map.finish(selections);
            }
            if let Some(map) = bookmarks {
                map.finish(anchors);
            }
            Some(Outcome::ReplaceAll(output, total))
        }

        _ => candidate.or(first).map(|r| Outcome::Select(vec![r])),
    })
}

#[cfg(test)]
mod tests {
    use super::{Operation::*, *};
    const RX: Options = Options {
        regex: true,
        case: true,
        word: false,
        words: WordRules::Standard,
    };

    #[test]
    fn literal_commands_check_for_cancellation_even_without_a_hit() {
        let rope = Rope::from("a".repeat(32_768).as_str());
        for op in [Prev, Next, Replace, ReplaceAll, Select] {
            let checks = std::cell::Cell::new(0);
            let stop = || {
                checks.set(checks.get() + 1);
                checks.get() == 5
            };
            let source = Source::slice(&rope, 0..rope.len()).with_cancel(&stop);
            let result = run_mapped(
                &source,
                "absent",
                "",
                &mut [],
                &mut [],
                op,
                Options::default(),
            );
            assert!(matches!(result, Err(Error::Cancelled)));
            assert_eq!(checks.get(), 5);
        }
    }

    #[test]
    fn cancellation_discards_partial_replacements_and_position_maps() {
        let rope = Rope::from("a".repeat(32_768).as_str());
        for (query, options) in [("a", Options::default()), ("(a)", RX), ("a(?=a)", RX)] {
            let checks = std::cell::Cell::new(0);
            // Only regex needs to copy the entire source before matching.
            let limit = if options.regex {
                rope.chunks().count() + 7
            } else {
                5
            };
            let stop = || {
                checks.set(checks.get() + 1);
                checks.get() >= limit
            };
            let source = Source::slice(&rope, 0..rope.len()).with_cancel(&stop);
            let mut selections = [(1..5, true)];
            let mut anchors = [(2..2, false)];
            let result = run_mapped(
                &source,
                query,
                "longer",
                &mut selections,
                &mut anchors,
                ReplaceAll,
                options,
            );
            assert!(matches!(result, Err(Error::Cancelled)));
            assert_eq!(selections, [(1..5, true)]);
            assert_eq!(anchors, [(2..2, false)]);
        }
    }

    #[test]
    fn literal_replacement_copies_cross_chunk_gaps_inside_the_scope() {
        let head = "ab🙂";
        let scope = format!("{}ababa中ab{}", "长\n".repeat(4096), "🙂".repeat(4096));
        let rope = Rope::from(format!("{head}{scope}ab").as_str());
        let source = Source::slice(&rope, head.len()..head.len() + scope.len());
        let mut positions = [(rope.len()..rope.len(), false)];
        let result = run_mapped(
            &source,
            "ab",
            "界",
            &mut positions,
            &mut [],
            ReplaceAll,
            Options::default(),
        )
        .unwrap();
        assert_eq!(
            result,
            Some(Outcome::ReplaceAll(scope.replace("ab", "界"), 3))
        );
        let end = rope.len() + 3;
        assert_eq!(positions, [(end..end, false)]);
    }

    #[test]
    fn actual_line_breaks_and_tabs_keep_literal_paths_and_regex_captures() {
        assert_eq!(unquote(r"a\nb\tc"), "a\nb\tc");
        assert_eq!(unquote("a\tC:\\temp\\new"), "a\tC:\\temp\\new");
        let original = "a\nC:\\new\\tools";
        let changed = "b\nC:\\test\\next";
        assert_eq!(
            run(
                original,
                "a\r\nC:\\new\\tools",
                "b\rC:\\test\\next",
                0..0,
                ReplaceAll,
                Options::default()
            )
            .unwrap(),
            Some(Outcome::ReplaceAll(changed.to_string(), 1)),
        );
        assert_eq!(
            run(
                "A\nB",
                "(.)\r\n(.)",
                "$2\r\n$1\tC:\\new",
                0..0,
                ReplaceAll,
                RX
            )
            .unwrap(),
            Some(Outcome::ReplaceAll("B\nA\tC:\\new".into(), 1)),
        );
    }

    #[test]
    fn scoped_matches_use_document_offsets_and_never_replace_an_outside_selection() {
        let rope = Rope::from("🙂ab ab ab ab");
        let source = Source::slice(&rope, 7..12);
        for opts in [Options::default(), RX] {
            let search = |op, cursor| {
                run_mapped(
                    &source,
                    "ab",
                    "X",
                    &mut [(cursor, false)],
                    &mut [],
                    op,
                    opts,
                )
                .unwrap()
            };
            let both = Some(Outcome::Select(vec![7..9, 10..12]));
            assert_eq!(search(Select, 7..12), both);
            assert_eq!(search(Preview, 7..12), both);
            for (op, cursor, expected) in [
                (Next, 10..12, 7..9),
                (Prev, 7..9, 10..12),
                (Replace, 4..6, 7..9),
                (Replace, 13..15, 7..9),
            ] {
                assert_eq!(search(op, cursor), Some(Outcome::Select(vec![expected])));
            }
            assert_eq!(
                search(Replace, 10..12),
                Some(Outcome::Replace(10..12, "X".into()))
            );
            assert_eq!(
                search(ReplaceAll, 13..15),
                Some(Outcome::ReplaceAll("X X".into(), 2))
            );
            assert_eq!(
                run_mapped(&source, "ab ab ab", "X", &mut [], &mut [], ReplaceAll, opts).unwrap(),
                None
            );
        }
    }

    #[test]
    fn scoped_regex_wraps_from_outside_but_keeps_the_exact_end_searchable() {
        let rope = Rope::from("XaY");
        let source = Source::slice(&rope, 1..2);
        let search = |op, cursor| {
            run_mapped(&source, "a|$", "!", &mut [(cursor, false)], &mut [], op, RX).unwrap()
        };
        for (op, cursor, expected) in [
            (Next, 3..3, 1..2),
            (Replace, 3..3, 1..2),
            (Prev, 3..3, 2..2),
            (Next, 1..2, 2..2),
        ] {
            assert_eq!(search(op, cursor), Some(Outcome::Select(vec![expected])));
        }
        assert_eq!(
            search(Replace, 2..2),
            Some(Outcome::Replace(2..2, "!".into()))
        );
    }

    #[test]
    fn scoped_captures_map_bookmarks_and_reversed_selections_across_the_edit() {
        let rope = Rope::from("前a1\na2后");
        let source = Source::slice(&rope, 3..8);
        let mut selections = [(3..8, true), (8..11, false)];
        let mut anchors = [(0..0, false), (6..6, false), (8..8, false)];
        assert_eq!(
            run_mapped(
                &source,
                r"a(\d)",
                "第$1",
                &mut selections,
                &mut anchors,
                ReplaceAll,
                RX,
            )
            .unwrap(),
            Some(Outcome::ReplaceAll("第1\n第2".into(), 2))
        );
        assert_eq!(selections, [(3..12, true), (12..15, false)]);
        assert_eq!(anchors, [(0..0, false), (8..8, false), (12..12, false)]);
    }

    #[test]
    fn unicode_selection_and_wrap() {
        let text = "中文 1 中";
        for op in [Next, Prev] {
            let Some(Outcome::Select(ranges)) = run(text, "中", "", 0..3, op, RX).unwrap() else {
                panic!("expected one selection");
            };
            assert_eq!(ranges.len(), 1);
            assert_eq!(ranges[0], 9..12);
        }
        assert_eq!(
            run(text, "中", "", 0..3, Select, RX).unwrap(),
            Some(Outcome::Select(vec![0..3, 9..12]))
        );
    }

    #[test]
    fn replacement_dialects_and_limits() {
        for suffix in ["", r"\k<$id>"] {
            let query = format!(r"(?<$id>foo)(?<js_capture_0>bar){suffix}");
            let text = if suffix.is_empty() {
                "foobar"
            } else {
                "foobarfoo"
            };
            assert_eq!(
                run(text, &query, "${js_capture_0}/${$id}", 0..0, ReplaceAll, RX).unwrap(),
                Some(Outcome::ReplaceAll("bar/foo".into(), 1))
            );
            assert!(run(text, &query, "${js_capture_1}", 0..0, ReplaceAll, RX).is_err());
        }
        for replacement in ["${2}", "${missing}"] {
            assert!(run("07", "(07)", replacement, 0..2, ReplaceAll, RX).is_err());
        }
        assert_eq!(
            run("07", "(?P<hour>07)", "$$${hour}h", 0..2, Replace, RX).unwrap(),
            Some(Outcome::Replace(0..2, "$07h".into()))
        );
        assert_eq!(
            run(
                "07:30",
                r"(\d+):(\d+)",
                r"$1h$2 $& $$ $12\n",
                0..0,
                ReplaceAll,
                RX
            )
            .unwrap(),
            Some(Outcome::ReplaceAll("07h30 07:30 $ 072\n".into(), 1))
        );
        assert_eq!(
            run("a1 中3", r"(\p{L})(\d)", "$2$1", 0..0, ReplaceAll, RX).unwrap(),
            Some(Outcome::ReplaceAll("1a 3中".into(), 2))
        );
        assert_eq!(
            run("axbxb", "b", "β", 2..3, Replace, RX).unwrap(),
            Some(Outcome::Replace(2..3, "β".into()))
        );
        assert!(run("abc", "(", "", 0..0, Next, RX).is_err());
        for bad in [r"(a)\2", r"(?<x>abc)\k<y>", r"[a--b]"] {
            assert!(run("abc", bad, "X", 0..0, ReplaceAll, RX).is_err());
        }
        assert!(run(&"x".repeat(1025), "x", "", 0..0, Select, RX).is_err());
        assert!(
            run(
                &"x".repeat(4097),
                "(x+)",
                &"$1".repeat(8192),
                0..0,
                ReplaceAll,
                RX
            )
            .is_err()
        );
    }

    #[test]
    fn lookaround_backreference_and_zero_width_unicode() {
        for (pattern, replacement, text, expected, count) in [
            (r"\uD83D\uDE42", "x", "🙂🙃", "x🙃", 1),
            (r"\u{1F642}", "x", "🙂🙃", "x🙃", 1),
            (r"[[]", "x", "a[b", "axb", 1),
            (r"[a&&b]", "x", "a&b", "xxx", 3),
            (r"a\/b", "x", "a/b", "x", 1),
            (r"\cI", "x", "a\tb", "axb", 1),
            (r"\0", "x", "\0a\0", "xax", 2),
            (r"[a-z--b]", "x", "0Az!.-", "xxx!xx", 5),
            (r"[^--a]", "x", "0Az", "0Ax", 1),
            (r"[--a]", "x", "0Az!.-", "xxz!xx", 4),
            (r"[!--a]", "x", "0Az!.-", "0Azx.x", 2),
            (r"[A-\x5a--b]", "x", "0Az!.-", "xxz!xx", 4),
            (r"(?s:x).", "!", "x\u{2028}xZ", "x\u{2028}!", 1),
            (
                r"(?s:(?-s:x.)|y.)",
                "!",
                "x\u{2028}y\u{2029}",
                "x\u{2028}!",
                1,
            ),
            (
                r"(?-m:^x$)|a",
                "!",
                "a\u{2028}x\u{2029}x",
                "!\u{2028}x\u{2029}x",
                1,
            ),
            (r"(?i:\b\w+\b)", "x", "ſK中", "x中", 1),
            (r"^.$", "x", "a\u{2028}b\u{2029}c", "x\u{2028}x\u{2029}x", 3),
            (r".", "x", "a\u{2028}b\u{2029}c", "x\u{2028}x\u{2029}x", 3),
            (r"(?<name>foo) \k<name>", "$1", "foo foo", "foo", 1),
            (r"(?<$id>foo)\k<$id>", "$1", "foofoo", "foo", 1),
            (r"(?<a>x)\1\k<a>", "$1$2", "xxx", "x$2", 1),
            (r"(?<字>中)(文)\k<字>\2", "$1$2", "中文中文", "中文", 1),
            (r"(a)?b\1", "$1$2", "b", "undefined$2", 1),
            (r"(?<a>x)?b\k<a>", "${a}y", "b xbx", "y xy", 2),
            ("(a)|(bc)", "$1/$2", "a bc", "a/undefined undefined/bc", 2),
            (r"(?<=ab+)x", "y", "ax abx abbbx", "ax aby abbby", 2),
            (r"\bcat(?=猫)", "x", "中cat猫", "中x猫", 1),
            (r"\Bat(?=猫)", "x", "中cat猫", "中cx猫", 1),
            (r"[^]", "x", "中\n猫", "xxx", 3),
            (r"(?<!ab+)x", "y", "ax abx abbbx", "ay abx abbbx", 1),
            (
                r"\b(\w+)\b",
                "$0:$name:$3:$1",
                "中ab中",
                "中$0:$name:$3:ab中",
                1,
            ),
            (r"[\d_]+", "n", "７7_６", "７n６", 1),
            (r"\\d", "n", r"\d4", "n4", 1),
            (r"\s", ".", "\u{feff}a\u{85}", ".a\u{85}", 1),
            (r"(?<=中)a(?=文)", "字", "中a文", "中字文", 1),
            (r"(\w+) \1", "$1", "beta beta", "beta", 1),
            (r"(?=中)", "甲", "中中", "甲中甲中", 2),
            ("^", ">", "中\n文", ">中\n>文", 2),
        ] {
            assert_eq!(
                run(text, pattern, replacement, 0..0, ReplaceAll, RX).unwrap(),
                Some(Outcome::ReplaceAll(expected.into(), count))
            );
        }
    }

    #[test]
    fn regex_previous_and_wrap_use_the_cursor_as_the_search_boundary() {
        for (text, pattern, at, op, expected) in [
            ("aaaa", "aa", 1, Prev, 1..3),
            ("aaaa", "aa", 3, Next, 0..2),
            ("aaaa", "a+", 2, Prev, 0..2),
            ("abc", "b$", 2, Next, 1..2),
            ("foobarfoobar", "foo(?=bar)", 3, Prev, 6..9),
        ] {
            let Some(Outcome::Select(found)) = run(text, pattern, "", at..at, op, RX).unwrap()
            else {
                panic!()
            };
            assert_eq!(found[0], expected);
        }
        assert_eq!(run("abc", "(?<=b)$", "!", 2..2, Replace, RX).unwrap(), None);
    }

    #[test]
    fn regex_starts_at_the_selection_and_keeps_assertion_context() {
        for pattern in ["aa", "(?<=a)aa", "a(?=a)a"] {
            let Some(Outcome::Select(found)) = run("aaaa", pattern, "", 1..1, Next, RX).unwrap()
            else {
                panic!()
            };
            assert_eq!(found[0], 1..3);
            assert_eq!(
                run("aaaa", pattern, "X", 1..3, Replace, RX).unwrap(),
                Some(Outcome::Replace(1..3, "X".into()))
            );
        }
        assert_eq!(
            run(
                "Sſ kK",
                r"\b\w+\b",
                "X",
                0..0,
                ReplaceAll,
                Options { case: false, ..RX }
            )
            .unwrap(),
            Some(Outcome::ReplaceAll("X X".into(), 2))
        );
    }

    #[test]
    fn navigation_respects_overlapping_literals_and_punctuation_boundaries() {
        for op in [Next, Prev] {
            let Some(Outcome::Select(found)) =
                run("aaa", "aa", "", 1..1, op, Options::default()).unwrap()
            else {
                panic!()
            };
            assert_eq!(found.as_slice(), std::slice::from_ref(&(1..3)));
        }
        assert_eq!(
            run("aaa", "aa", "x", 1..3, Replace, Options::default()).unwrap(),
            Some(Outcome::Replace(1..3, "x".into()))
        );
        assert_eq!(
            run("aaa", "aa", "x", 0..0, ReplaceAll, Options::default()).unwrap(),
            Some(Outcome::ReplaceAll("xa".into(), 1))
        );
        for regex in [false, true] {
            let opts = Options {
                regex,
                word: true,
                case: true,
                words: WordRules::Standard,
            };
            assert_eq!(
                run("a-b", "-", "!", 0..0, ReplaceAll, opts).unwrap(),
                Some(Outcome::ReplaceAll("a!b".into(), 1))
            );
        }
        assert_eq!(run("abc", "[]", "", 0..0, Next, RX).unwrap(), None);
    }

    #[test]
    fn literal_nfkd_maps_to_source_and_never_replaces_partial_characters() {
        let text = "é e\u{301} e Ｅ ﬁ";
        assert_eq!(
            run(text, "e", "", 0..0, Select, Options::default()).unwrap(),
            Some(Outcome::Select(vec![3..4, 7..8, 9..12]))
        );
        for (query, result, count) in [
            ("é", "X X e Ｅ ﬁ", 2),
            ("e", "é X\u{301} X X ﬁ", 3),
            ("fi", "é e\u{301} e Ｅ X", 1),
        ] {
            assert_eq!(
                run(text, query, "X", 0..0, ReplaceAll, Options::default()).unwrap(),
                Some(Outcome::ReplaceAll(result.into(), count))
            );
        }
        for op in [Preview, Next, Prev, Select, Replace, ReplaceAll] {
            assert_eq!(
                run("ﬁ", "f", "X", 0..3, op, Options::default()).unwrap(),
                None
            );
        }
        assert_eq!(
            run(
                "Ｅ",
                "e",
                "x",
                0..0,
                ReplaceAll,
                Options {
                    case: true,
                    ..Default::default()
                }
            )
            .unwrap(),
            None
        );
        assert_eq!(run("Ｅ", "E", "x", 0..0, ReplaceAll, RX).unwrap(), None);
    }

    #[test]
    fn preview_only_counts_replaceable_unicode_matches() {
        let options = Options::default();
        for (text, query, ranges, result) in [
            ("ﬁii ii", "ii", vec![3..5, 6..8], "ﬁX X"),
            ("fﬁ ff ﬀ", "ff", vec![5..7, 8..11], "fﬁ X X"),
            ("ﬁ ﬁfi", "fi", vec![0..3, 4..7, 7..9], "X XX"),
            ("é Ｅ e", "e", vec![3..6, 7..8], "é X X"),
            ("ΟΣ οσ", "ΟΣ", vec![0..4, 5..9], "X X"),
        ] {
            for op in [Preview, Select] {
                assert_eq!(
                    run(text, query, "", 0..0, op, options).unwrap(),
                    Some(Outcome::Select(ranges.clone()))
                );
            }
            assert_eq!(
                run(text, query, "", 0..0, Next, options).unwrap(),
                Some(Outcome::Select(vec![ranges[0].clone()]))
            );
            assert_eq!(
                run(text, query, "X", 0..0, ReplaceAll, options).unwrap(),
                Some(Outcome::ReplaceAll(result.to_owned(), ranges.len()))
            );
        }
    }

    #[test]
    fn whole_word_uses_editor_language_but_regex_boundaries_remain_ecmascript() {
        let text = "const $foo = foo + foo$";
        let standalone = Some(Outcome::Select(std::iter::once(13..16).collect()));
        for regex in [false, true] {
            let defaults = Options {
                regex,
                word: true,
                ..Default::default()
            };
            let js = Options {
                words: WordRules::JavaScript,
                ..defaults
            };
            for op in [Preview, Select, Next, Prev] {
                assert_eq!(run(text, "foo", "", 0..0, op, js).unwrap(), standalone);
            }
            assert_eq!(
                run(text, "foo", "bar", 7..10, Replace, js).unwrap(),
                standalone
            );
            assert_eq!(
                run(text, "foo", "bar", 0..0, ReplaceAll, js).unwrap(),
                Some(Outcome::ReplaceAll("const $foo = bar + foo$".into(), 1))
            );
            assert_eq!(
                run(text, "foo", "bar", 0..0, ReplaceAll, defaults).unwrap(),
                Some(Outcome::ReplaceAll("const $bar = bar + bar$".into(), 3))
            );
        }
        let js = Options {
            words: WordRules::JavaScript,
            ..RX
        };
        assert_eq!(
            run(text, r"\bfoo\b", "", 0..0, Preview, js).unwrap(),
            Some(Outcome::Select(vec![7..10, 13..16, 19..22]))
        );
    }

    #[test]
    fn literal_escapes_whole_word_and_dollar() {
        let options = Options {
            word: true,
            ..Default::default()
        };
        assert_eq!(
            run("A\tB a\tbX", r"a\tb", r"$1\n", 0..0, ReplaceAll, options).unwrap(),
            Some(Outcome::ReplaceAll("$1\n a\tbX".into(), 1))
        );
    }

    #[test]
    fn select_all_stops_at_capacity_without_partial_results() {
        for options in [Options::default(), RX] {
            let text = "中".repeat(MAX_SELECTIONS);
            let Some(Outcome::Select(ranges)) =
                run(&text, "中", "", 0..0, Select, options).unwrap()
            else {
                panic!("expected all matches");
            };
            assert_eq!(ranges.len(), MAX_SELECTIONS);
            assert!(matches!(
                run(&(text + "中"), "中", "", 0..0, Select, options),
                Err(Error::Selections)
            ));
        }
        assert!(matches!(
            run(&"x".repeat(200_001), "x", "", 0..0, ReplaceAll, RX),
            Err(Error::Matches)
        ));
    }
}
