//! Pure operations on a selection or its complete logical lines. No clipboard,
//! disk access, locale-dependent sorting, or editor changes on failure.
use base64::{Engine, engine::general_purpose::STANDARD};
use percent_encoding::{NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};
use std::{cmp::Ordering, collections::HashSet, fmt::Write};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

pub(super) const LIMIT: usize = 32 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Op {
    Pretty,
    Compact,
    Validate,
    Sort,
    Descending,
    Natural,
    Reverse,
    CollapseBlank,
    IndentTabs,
    IndentSpaces,
    Dedup,
    Duplicates,
    RemoveBlank,
    TrimEnd,
    Trim,
    Affix,
    Join,
    Upper,
    Lower,
    Base64,
    FromBase64,
    Url,
    FromUrl,
    Unicode,
    FromUnicode,
    Rectangle,
    Number,
}

#[derive(Debug, PartialEq)]
pub(super) enum Error {
    Size,
    Lines,
    Json(usize, usize),
    Base64,
    Url,
    Unicode,
    Binary,
    Rectangle,
    TooManySelections,
    Multiple,
    Sequence,
}

type Result<T> = std::result::Result<T, Error>;

impl Op {
    pub(super) fn whole_lines(self) -> bool {
        matches!(
            self,
            Self::Sort
                | Self::Descending
                | Self::Natural
                | Self::Reverse
                | Self::CollapseBlank
                | Self::IndentTabs
                | Self::IndentSpaces
                | Self::Dedup
                | Self::Duplicates
                | Self::RemoveBlank
                | Self::TrimEnd
                | Self::Trim
                | Self::Affix
                | Self::Join
                | Self::Number
        )
    }

    pub(super) fn filters_lines(self) -> bool {
        matches!(
            self,
            Self::Dedup
                | Self::Duplicates
                | Self::RemoveBlank
                | Self::CollapseBlank
                | Self::Reverse
        )
    }

    pub(super) fn apply(
        self,
        input: &str,
        args: &[String; 2],
        indent: usize,
        marks: &mut [(usize, usize)],
    ) -> Result<String> {
        use Op::*;
        if input.len() > LIMIT {
            return Err(Error::Size);
        }
        let output = match self {
            Pretty | Compact | Validate => {
                serde_json::from_str::<serde::de::IgnoredAny>(input)
                    .map_err(|e| Error::Json(e.line(), e.column()))?;
                if self == Validate {
                    return Ok(String::new());
                }
                format_json(input, if self == Pretty { indent } else { 0 })?
            }
            Upper => input.to_uppercase(),
            Lower => input.to_lowercase(),
            Base64 => {
                if input.len().div_ceil(3) * 4 > LIMIT {
                    return Err(Error::Size);
                }
                STANDARD.encode(input)
            }
            FromBase64 => {
                let compact: Vec<_> = input.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
                let bytes = STANDARD.decode(compact).map_err(|_| Error::Base64)?;
                String::from_utf8(bytes).map_err(|_| Error::Binary)?
            }
            Url => {
                // RFC 3986 component encoding. A literal '+' is never a space.
                const RESERVED: &percent_encoding::AsciiSet = &NON_ALPHANUMERIC
                    .remove(b'-')
                    .remove(b'_')
                    .remove(b'.')
                    .remove(b'~');
                let mut encoded = String::new();
                for part in utf8_percent_encode(input, RESERVED) {
                    append(&mut encoded, part)?;
                }
                encoded
            }
            FromUrl => {
                for (i, _) in input.match_indices('%') {
                    if !input
                        .as_bytes()
                        .get(i + 1..i + 3)
                        .is_some_and(|pair| pair.iter().all(u8::is_ascii_hexdigit))
                    {
                        return Err(Error::Url);
                    }
                }
                percent_decode_str(input)
                    .decode_utf8()
                    .map_err(|_| Error::Binary)?
                    .into_owned()
            }
            Unicode => {
                let mut out = String::new();
                for unit in input.encode_utf16() {
                    if unit < 128 && unit != b'\\' as u16 {
                        out.push(unit as u8 as char);
                    } else {
                        let _ = write!(out, "\\u{unit:04X}");
                    }
                    if out.len() > LIMIT {
                        return Err(Error::Size);
                    }
                }
                out
            }
            FromUnicode => unicode_decode(input)?,
            Rectangle => return Err(Error::Rectangle),
            _ => lines(self, input, args, indent.clamp(1, 8), marks)?,
        };
        if output.len() > LIMIT {
            return Err(Error::Size);
        }
        if matches!(self, FromBase64 | FromUrl | FromUnicode) {
            crate::storage::validate_text(&output).map_err(|_| Error::Binary)?;
            return Ok(crate::storage::normalize_lines(output));
        }
        Ok(output)
    }
}

fn append(output: &mut String, part: &str) -> Result<()> {
    if output.len() + part.len() > LIMIT {
        return Err(Error::Size);
    }
    output.push_str(part);
    Ok(())
}

fn unicode_decode(mut input: &str) -> Result<String> {
    fn read_unit(input: &str) -> Result<u16> {
        let digits = input
            .get(..4)
            .filter(|s| s.bytes().all(|b| b.is_ascii_hexdigit()))
            .ok_or(Error::Unicode)?;
        u16::from_str_radix(digits, 16).map_err(|_| Error::Unicode)
    }
    let mut text = String::new();
    while let Some((prefix, rest)) = input.split_once("\\u") {
        text.push_str(prefix);
        let first = read_unit(rest)?;
        input = &rest[4..];
        let code = if (0xd800..=0xdbff).contains(&first) {
            let rest = input.strip_prefix("\\u").ok_or(Error::Unicode)?;
            let second = read_unit(rest)?;
            if !(0xdc00..=0xdfff).contains(&second) {
                return Err(Error::Unicode);
            }
            input = &rest[4..];
            0x10000 + ((u32::from(first) - 0xd800) << 10) + u32::from(second) - 0xdc00
        } else {
            u32::from(first)
        };
        text.push(char::from_u32(code).ok_or(Error::Unicode)?);
    }
    text.push_str(input);
    Ok(text)
}

// Validate separately and rewrite only JSON whitespace. Deserializing into
// Value would discard duplicate keys, reorder objects and round some numbers.
fn format_json(input: &str, indent: usize) -> Result<String> {
    let mut out = String::with_capacity(input.len());
    let mut depth = 0usize;
    let mut quoted = false;
    let mut escaped = false;
    let mut prev = None;
    for c in input.chars() {
        if quoted {
            if !escaped && c == '"' {
                quoted = false;
            }
            escaped = !escaped && c == '\\';
        } else {
            if c.is_ascii_whitespace() {
                continue;
            }
            let close = matches!(c, '}' | ']');
            let open_before = matches!(prev, Some('{' | '['));
            if close {
                depth = depth.checked_sub(1).ok_or(Error::Size)?;
            }
            if indent != 0 {
                // Empty containers stay inline. Entering or leaving a
                // non-empty one starts a new line, as does the next member.
                if (close != open_before) || prev == Some(',') {
                    let spaces = depth.saturating_mul(indent);
                    if spaces >= LIMIT.saturating_sub(out.len()) {
                        return Err(Error::Size);
                    }
                    out.push('\n');
                    out.extend(std::iter::repeat_n(' ', spaces));
                } else if prev == Some(':') {
                    out.push(' ');
                }
            }
            if matches!(c, '{' | '[') {
                depth += 1;
            }
            quoted = c == '"';
        }
        prev = Some(c);
        out.push(c);
        if out.len() > LIMIT {
            return Err(Error::Size);
        }
    }
    if input.ends_with('\n') {
        append(&mut out, "\n")?;
    }
    Ok(out)
}

// Compare decimal runs by significant length, then digits, without assuming
// that an integer in a filename fits a machine word. Preserve equal keys.
fn natural(mut a: &[u8], mut b: &[u8]) -> Ordering {
    while let (Some(&x), Some(&y)) = (a.first(), b.first()) {
        if x.is_ascii_digit() && y.is_ascii_digit() {
            let (left, rest_a) = a.split_at(a.iter().take_while(|x| x.is_ascii_digit()).count());
            let (right, rest_b) = b.split_at(b.iter().take_while(|x| x.is_ascii_digit()).count());
            let left = &left[left.iter().take_while(|x| **x == b'0').count()..];
            let right = &right[right.iter().take_while(|x| **x == b'0').count()..];
            let order = left.len().cmp(&right.len()).then_with(|| left.cmp(right));
            if order != Ordering::Equal {
                return order;
            }
            a = rest_a;
            b = rest_b;
        } else if x != y {
            return x.cmp(&y);
        } else {
            a = &a[1..];
            b = &b[1..];
        }
    }
    a.len().cmp(&b.len())
}

pub(super) fn sequence(args: &[String; 2], index: usize) -> Result<i64> {
    let integer = |s: &str| s.trim().parse::<i64>().map_err(|_| Error::Sequence);
    // Evaluate in i128 so that an intermediate product can exceed i64 even if
    // the final result is in range.
    let n = i128::from(integer(&args[0])?) + index as i128 * i128::from(integer(&args[1])?);
    n.try_into().map_err(|_| Error::Sequence)
}

fn lines(
    op: Op,
    input: &str,
    args: &[String; 2],
    indent: usize,
    marks: &mut [(usize, usize)],
) -> Result<String> {
    use Op::*;
    let mut rows = input
        .split_terminator('\n')
        .take(1_000_001)
        .collect::<Vec<_>>();
    if rows.len() > 1_000_000 {
        return Err(Error::Lines);
    }
    // Filtered lines stay in source order. Resolve just the marked rows as
    // the filter visits them, without building a table for the entire input.
    let mut pending = marks.iter_mut().peekable();
    let (mut source, mut target) = (0, 0);
    let mut retain = |keep: bool| {
        if let Some(mark) = pending.next_if(|m| m.0 == source) {
            mark.1 = target;
        }
        source += 1;
        target += usize::from(keep);
        keep
    };
    match op {
        Sort => rows.sort_unstable(),
        Reverse => {
            for (row, target) in marks {
                *target = rows.len().saturating_sub(*row + 1);
            }
            rows.reverse();
        }
        CollapseBlank => {
            let mut blank = false;
            rows.retain(|line| {
                let now = line.trim().is_empty();
                let keep = !blank || !now;
                blank = now;
                retain(keep)
            });
        }
        Descending => rows.sort_unstable_by(|a, b| b.cmp(a)),
        Natural => rows.sort_by(|a, b| natural(a.as_bytes(), b.as_bytes())),
        Duplicates | Dedup => {
            let mut seen = HashSet::new();
            if op == Duplicates {
                let mut duplicates = HashSet::new();
                for &line in &rows {
                    if !seen.insert(line) {
                        duplicates.insert(line);
                    }
                }
                rows.retain(|line| retain(duplicates.remove(line)));
            } else {
                rows.retain(|line| retain(seen.insert(*line)));
            }
        }
        RemoveBlank => rows.retain(|s| retain(!s.trim().is_empty())),
        _ => {}
    }
    let mut output = String::new();
    for (i, line) in rows.iter().copied().enumerate() {
        if i > 0 {
            append(&mut output, if op == Join { &args[0] } else { "\n" })?;
        }
        match op {
            IndentTabs | IndentSpaces => {
                let rest = line.trim_start_matches([' ', '\t']);
                let cols = line[..line.len() - rest.len()].bytes().fold(0, |col, b| {
                    col + if b == b'\t' { indent - col % indent } else { 1 }
                });
                let (tabs, spaces) = if op == IndentTabs {
                    (cols / indent, cols % indent)
                } else {
                    (0, cols)
                };
                if output.len() + tabs + spaces > LIMIT {
                    return Err(Error::Size);
                }
                output.extend(std::iter::repeat_n('\t', tabs));
                output.extend(std::iter::repeat_n(' ', spaces));
                append(&mut output, rest)?;
            }
            Trim => append(&mut output, line.trim())?,
            TrimEnd => append(&mut output, line.trim_end())?,
            Affix => {
                append(&mut output, &args[0])?;
                append(&mut output, line)?;
                append(&mut output, &args[1])?;
            }
            Number => {
                append(&mut output, &format!("{}\t", sequence(args, i)?))?;
                append(&mut output, line)?;
            }
            _ => append(&mut output, line)?,
        }
    }
    if input.ends_with('\n') && !rows.is_empty() {
        append(&mut output, "\n")?;
    }
    Ok(output)
}

// Columns are display cells in the logical line. Never split a tab, a wide
// character or an extended grapheme, even when one edge falls inside it.
fn next_column(column: usize, cluster: &str, tab_size: usize) -> usize {
    column
        + if cluster == "\t" {
            tab_size - column % tab_size
        } else {
            cluster.width()
        }
}

pub(super) fn width(s: &str, tab_size: usize) -> usize {
    s.graphemes(true)
        .fold(0, |n, g| next_column(n, g, tab_size))
}

pub(super) fn offset(s: &str, goal: usize, tab_size: usize) -> usize {
    let mut column = 0;
    for (byte, g) in s.grapheme_indices(true) {
        let next = next_column(column, g, tab_size);
        if next > goal {
            return byte;
        }
        column = next;
    }
    s.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use Op::*;

    fn run(op: Op, source: &str) -> Result<String> {
        op.apply(source, &Default::default(), 2, &mut [])
    }

    #[test]
    fn json_rewrites_only_insignificant_whitespace() {
        let s = r#"{"z":1.001e+300,"s":"a, : \\\"[x]","a":[{},[],123456789012345678901],"z":-0}"#;
        let pretty = run(Pretty, s).unwrap();
        assert!(pretty.starts_with("{\n  \"z\": 1.001e+300,\n  \"s\":"));
        assert_eq!(run(Compact, &pretty).unwrap(), s);
        for invalid in ["{", "true false", "[1,]", r#"{"a": 01}"#, r#""\x""#] {
            assert!(matches!(run(Pretty, invalid), Err(Error::Json(..))));
        }
        assert_eq!(run(Pretty, "{}\n").unwrap(), "{}\n");
        assert_eq!(
            run(Pretty, &format!("{}{}", "[".repeat(6000), "]".repeat(6000))),
            Err(Error::Size)
        );
    }

    #[test]
    fn codecs_round_trip_and_reject_malformed_text() {
        let s = r#"a b+%&/中💡\u1234"#;
        for (encode, decode) in [(Base64, FromBase64), (Url, FromUrl), (Unicode, FromUnicode)] {
            assert_eq!(run(decode, &run(encode, s).unwrap()).unwrap(), s);
        }
        assert_eq!(run(Url, "a -_.~+/").unwrap(), "a%20-_.~%2B%2F");
        assert_eq!(run(FromUrl, "%2B+").unwrap(), "++");
        assert_eq!(run(FromBase64, "/w=="), Err(Error::Binary));
        assert_eq!(run(FromBase64, "aG Vs\nbG8=").unwrap(), "hello");
        for s in ["%0", "%aX", "%ZZ", "%"] {
            assert_eq!(run(FromUrl, s), Err(Error::Url));
        }
        for s in [r"\uDFFF", r"\uDExx", r"\uD800\u0041", r"\u0中"] {
            assert_eq!(run(FromUnicode, s), Err(Error::Unicode));
        }
        assert_eq!(run(FromUnicode, r"\uD83D\uDCA1").unwrap(), "💡");
    }

    #[test]
    fn whole_line_operations_preserve_terminal_newlines_and_original_order() {
        assert_eq!(run(Dedup, "b\na\nb\na\nc\n").unwrap(), "b\na\nc\n");
        assert_eq!(run(Duplicates, "b\na\na\nb\nc").unwrap(), "b\na");
        assert_eq!(
            run(Natural, "a12\na02\na2\na1").unwrap(),
            "a1\na02\na2\na12"
        );
        assert_eq!(run(RemoveBlank, "a\n \t\n\nb\n").unwrap(), "a\nb\n");
        assert_eq!(run(Reverse, "甲\n乙\n丙\n").unwrap(), "丙\n乙\n甲\n");
        assert_eq!(run(CollapseBlank, "a\n\n \n\nb").unwrap(), "a\n\nb");
        let tabs = " \t    x\t3\n 中文";
        let spaces = IndentSpaces
            .apply(tabs, &Default::default(), 4, &mut [])
            .unwrap();
        assert_eq!(spaces, "        x\t3\n 中文");
        assert_eq!(
            IndentTabs
                .apply(&spaces, &Default::default(), 4, &mut [])
                .unwrap(),
            "\t\tx\t3\n 中文"
        );
        assert_eq!(run(Trim, " a \n\tb\n").unwrap(), "a\nb\n");
        assert_eq!(
            Join.apply("a\nb\n", &[", ".into(), "".into()], 2, &mut [])
                .unwrap(),
            "a, b\n"
        );
        assert_eq!(
            Affix
                .apply("a\nb", &["<".into(), ">".into()], 2, &mut [])
                .unwrap(),
            "<a>\n<b>"
        );
        assert_eq!(
            Number
                .apply("a\nb", &["0".into(), "-2".into()], 2, &mut [])
                .unwrap(),
            "0\ta\n-2\tb"
        );
        assert_eq!(
            sequence(&[i64::MAX.to_string(), "1".into()], 1),
            Err(Error::Sequence)
        );
    }

    #[test]
    fn visual_columns_preserve_grapheme_and_tab_boundaries() {
        let s = "a\t中e\u{301}🙂";
        assert_eq!(width(s, 4), 9);
        assert_eq!(offset(s, 3, 4), 1);
        assert_eq!(offset(s, 5, 4), 2);
        assert_eq!(&s[offset(s, 6, 4)..offset(s, 7, 4)], "e\u{301}");
        assert_eq!(offset(s, 40, 4), s.len());
    }

    #[test]
    fn decoders_reject_unsavable_controls_but_keep_log_escapes() {
        for (op, source) in [
            (FromBase64, "AQ=="),
            (FromUrl, "%01"),
            (FromUnicode, r"\u0001"),
            (FromUrl, "start%1Fend"),
            (FromUnicode, r"\u0000"),
        ] {
            assert_eq!(run(op, source), Err(Error::Binary), "{op:?}");
        }
        let log = run(FromUrl, "%1B%5B31m%07%08%09%0D%0Aline%0D").unwrap();
        assert_eq!(log, "\x1b[31m\x07\x08\t\nline\n");
        assert!(crate::storage::encoded_document(&crate::Document::default(), &log).is_ok());
    }
}
