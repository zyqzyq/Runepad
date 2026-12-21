//! Compute a single editor transaction on a read-only snapshot. Literal and
//! regex navigation use the same UTF-8 ranges, including when the panel is shut.
use std::ops::Range;

#[derive(Default, Clone, Copy, PartialEq)]
pub(super) struct Options {
    pub regex: bool,
    pub case: bool,
    pub word: bool,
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
    Replace(Range<usize>, String, Option<Range<usize>>),
    ReplaceAll(String, usize),
}

pub(super) const MAX_SELECTIONS: usize = 1024;
pub(super) const MAX_PATTERN: usize = 8192;
const MAX_OUTPUT: usize = 32 * 1024 * 1024;

#[derive(Debug)]
pub(super) enum Error {
    Pattern(String),
    Group,
    Output,
    Selections,
    Matches,
}

// CodeMirror unquotes these four escapes for literal search and both
// replacement modes. The editor stores normalized logical line breaks.
pub(super) fn unquote(raw: &str) -> String {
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
    result.replace("\r\n", "\n").replace('\r', "\n")
}

enum Capture<'a> {
    Linear(regex::Captures<'a>),
    Extended(fancy_regex::Captures<'a, str>),
}

impl Capture<'_> {
    fn range(&self, index: usize) -> Option<Range<usize>> {
        match self {
            Self::Linear(cap) => cap.get(index).map(|m| m.range()),
            Self::Extended(cap) => cap.get(index).map(|m| m.range()),
        }
    }
}

#[derive(Debug)]
enum Part<'a> {
    Text(&'a str),
    Group(usize),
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
            Part::Group(index)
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
        };
        append(out, value)?;
    }
    Ok(())
}

pub(super) fn word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

// CodeMirror only rejects a boundary that actually splits a word. A dash
// between two words and a zero-width regex match are both valid.
fn whole_word(text: &str, range: &Range<usize>) -> bool {
    range.is_empty()
        || [range.start, range.end].into_iter().all(|at| {
            !text[..at].chars().next_back().is_some_and(word_char)
                || !text[at..].chars().next().is_some_and(word_char)
        })
}

// Literal navigation may start inside a prior occurrence (aa in aaa).
// Replacement and Select All must still visit non-overlapping ranges.
fn literal_matches<'a>(
    re: &'a regex::Regex,
    text: &'a str,
    cursor: Range<usize>,
    op: Operation,
    word: bool,
) -> impl Iterator<Item = Result<Capture<'a>, Error>> + 'a {
    let mut start = 0;
    std::iter::from_fn(move || {
        loop {
            let cap = re.captures_at(text, start)?;
            let range = cap.get(0)?.range();
            let accepted = !word || whole_word(text, &range);
            start = if !accepted || op == Operation::Prev {
                text.ceil_char_boundary(range.start + 1)
            } else if op == Operation::Replace
                && range.start < cursor.start
                && cursor.start < range.end
            {
                cursor.start
            } else if matches!(op, Operation::Next | Operation::Replace)
                && range.start < cursor.end
                && cursor.end < range.end
            {
                cursor.end
            } else {
                range.end
            };
            if accepted {
                return Some(Ok(Capture::Linear(cap)));
            }
        }
    })
}

// The WebView ran RegExp with the u flag. JS shorthand word and digit classes
// still use ASCII, whereas Rust makes both Unicode by default. Keep escaped
// backslashes intact, including those inside bracket expressions.
fn web_pattern(query: &str, extended: bool) -> String {
    let mut pattern = String::with_capacity(query.len());
    let mut chars = query.chars();
    let mut in_class = false;
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            let Some(escaped) = chars.next() else {
                pattern.push(ch);
                break;
            };
            match escaped {
                'd' => pattern.push_str("[0-9]"),
                'D' => pattern.push_str("[^0-9]"),
                'w' => pattern.push_str("[a-zA-Z0-9_]"),
                'W' => pattern.push_str("[^a-zA-Z0-9_]"),
                's' => pattern.push_str(r"[\t-\r\x20\u{a0}\u{feff}\p{Zs}\u{2028}\u{2029}]"),
                'S' => pattern.push_str(r"[^\t-\r\x20\u{a0}\u{feff}\p{Zs}\u{2028}\u{2029}]"),
                'b' if in_class => pattern.push_str(r"\x08"),
                // fancy-regex does not allow disabling Unicode inline.
                // Spell the boundary with non-capturing assertions there.
                'b' if extended => pattern.push_str(
                    r"(?:(?<![a-zA-Z0-9_])(?=[a-zA-Z0-9_])|(?<=[a-zA-Z0-9_])(?![a-zA-Z0-9_]))",
                ),
                'B' if extended => pattern.push_str(
                    r"(?:(?<![a-zA-Z0-9_])(?![a-zA-Z0-9_])|(?<=[a-zA-Z0-9_])(?=[a-zA-Z0-9_]))",
                ),
                'b' => pattern.push_str(r"(?-u:\b)"),
                'B' => pattern.push_str(r"(?-u:\B)"),
                _ => {
                    pattern.push(ch);
                    pattern.push(escaped);
                }
            }
        } else {
            if ch == '[' && !in_class && chars.as_str().starts_with("^]") {
                // JavaScript's negated empty class includes logical newlines.
                chars.nth(1);
                pattern.push_str("(?s:.)");
                continue;
            } else if ch == '[' && !in_class && chars.as_str().starts_with(']') {
                chars.next();
                pattern.push_str(r"[^\s\S]");
                continue;
            } else if ch == '[' {
                in_class = true;
            } else if ch == ']' {
                in_class = false;
            }
            pattern.push(ch);
        }
    }
    pattern
}

pub(super) fn run(
    text: &str,
    query: &str,
    replacement: &str,
    cursor: Range<usize>,
    op: Operation,
    options: Options,
) -> Result<Option<Outcome>, Error> {
    if query.is_empty() {
        return Ok(None);
    }
    if query.len() > MAX_PATTERN {
        return Err(Error::Pattern("8192 bytes".into()));
    }
    let pattern = if options.regex {
        web_pattern(query, false)
    } else {
        regex::escape(&unquote(query))
    };
    let linear;
    let extended;
    let names: Vec<_>;
    let matches: Box<dyn Iterator<Item = Result<Capture<'_>, Error>> + '_>;
    match regex::RegexBuilder::new(&pattern)
        .multi_line(true)
        .case_insensitive(!options.case)
        .size_limit(2 << 20)
        .build()
    {
        Ok(re) => {
            linear = re;
            names = linear.capture_names().collect();
            matches = if !options.regex
                && (options.word
                    || matches!(op, Operation::Next | Operation::Prev | Operation::Replace))
            {
                Box::new(literal_matches(
                    &linear,
                    text,
                    cursor.clone(),
                    op,
                    options.word,
                ))
            } else {
                Box::new(linear.captures_iter(text).map(|c| Ok(Capture::Linear(c))))
            };
        }
        // Only take the backtracking path for lookarounds or backreferences.
        Err(_)
            if options.regex
                && (["(?=", "(?!", "(?<=", "(?<!", "\\k<"]
                    .iter()
                    .any(|s| pattern.contains(s))
                    || pattern
                        .as_bytes()
                        .windows(2)
                        .any(|w| w[0] == b'\\' && w[1].is_ascii_digit())) =>
        {
            extended = fancy_regex::RegexBuilder::new(&format!("(?m){}", web_pattern(query, true)))
                .case_insensitive(!options.case)
                .backtrack_limit(500_000)
                .max_prog_size(100_000)
                .delegate_size_limit(2 << 20)
                .delegate_dfa_size_limit(2 << 20)
                .build()
                .map_err(|e| Error::Pattern(e.to_string()))?;
            names = extended.capture_names().collect();
            matches = Box::new(extended.captures_iter(text).map(|cap| {
                cap.map(Capture::Extended)
                    .map_err(|e| Error::Pattern(e.to_string()))
            }));
        }
        Err(err) => return Err(Error::Pattern(err.to_string())),
    }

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
    let mut output = String::new();
    let mut last = 0;
    let mut total = 0;
    let mut first = None;
    let mut candidate = None;
    let mut replaced = false;
    for cap in matches {
        let cap = cap?;
        let Some(range) = cap.range(0) else { continue };
        if options.regex && options.word && !whole_word(text, &range) {
            continue;
        }
        total += 1;
        if total > 200_000 && options.regex {
            return Err(Error::Matches);
        }
        match op {
            Operation::Preview => {
                if !range.is_empty() {
                    selected.push(range);
                    if selected.len() >= 16_384 {
                        break;
                    }
                }
            }
            Operation::Select => {
                if total > MAX_SELECTIONS {
                    return Err(Error::Selections);
                }
                selected.push(range);
            }
            Operation::ReplaceAll => {
                append(&mut output, &text[last..range.start])?;
                expand(&mut output, text, &cap, &template)?;
                last = range.end;
            }
            Operation::Prev => {
                if range.end <= cursor.start && range != cursor {
                    candidate = Some(range.clone());
                }
                first = Some(range);
            }
            Operation::Next | Operation::Replace => {
                if op == Operation::Replace && range == cursor {
                    expand(&mut output, text, &cap, &template)?;
                    replaced = true;
                } else if range.start >= cursor.end && range != cursor {
                    if replaced {
                        let shift = |at| at - cursor.len() + output.len();
                        candidate = Some(shift(range.start)..shift(range.end));
                        break;
                    }
                    return Ok(Some(Outcome::Select(vec![range])));
                } else {
                    first.get_or_insert(range);
                }
            }
        }
    }
    if total == 0 {
        return Ok(None);
    }
    Ok(match op {
        Operation::Preview | Operation::Select => Some(Outcome::Select(selected)),
        Operation::ReplaceAll => {
            append(&mut output, &text[last..])?;
            Some(Outcome::ReplaceAll(output, total))
        }
        Operation::Replace if replaced => {
            // An overlapping literal at the old selection's start was just
            // changed. Its original offsets are no longer valid.
            let wrap = first.filter(|r| r.end <= cursor.start);
            Some(Outcome::Replace(cursor, output, candidate.or(wrap)))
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
    };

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
        for replacement in ["${2}", "${missing}"] {
            assert!(run("07", "(07)", replacement, 0..2, ReplaceAll, RX).is_err());
        }
        assert_eq!(
            run("07", "(?P<hour>07)", "$$${hour}h", 0..2, Replace, RX).unwrap(),
            Some(Outcome::Replace(0..2, "$07h".into(), None))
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
            Some(Outcome::Replace(2..3, "β".into(), Some(5..6)))
        );
        assert!(run("abc", "(", "", 0..0, Next, RX).is_err());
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
            Some(Outcome::Replace(1..3, "x".into(), None))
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
            };
            assert_eq!(
                run("a-b", "-", "!", 0..0, ReplaceAll, opts).unwrap(),
                Some(Outcome::ReplaceAll("a!b".into(), 1))
            );
        }
        assert_eq!(run("abc", "[]", "", 0..0, Next, RX).unwrap(), None);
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
