// The WebView ran RegExp with the u flag. JS shorthand word and digit classes
// still use ASCII, whereas Rust makes both Unicode by default. Keep escaped
// backslashes intact, including those inside bracket expressions.
pub(super) fn translate(query: &str, extended: bool, separators: bool, folded: bool) -> String {
    let dot_all = query.contains("(?s");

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
                '/' => pattern.push('/'),
                'c' if chars
                    .as_str()
                    .starts_with(|c: char| c.is_ascii_alphabetic()) =>
                {
                    if let Some(letter) = chars.next() {
                        pattern.push_str(&format!(r"\x{:02x}", (letter as u8) & 31));
                    }
                }
                'u' => {
                    // A pair of escaped UTF-16 surrogates denotes one scalar
                    // under /u. Rust rejects the halves as individual escapes.
                    let rest = chars.as_str();
                    if let Some(ch) = surrogate_pair(rest) {
                        chars.nth(9);
                        pattern.push(ch);
                    } else {
                        pattern.push_str(r"\u");
                    }
                }
                // In JS a backreference to a group that did not participate
                // succeeds with empty text. A participating group must still
                // match, so making the reference optional would be incorrect.
                '1'..='9' if extended && !in_class => {
                    let mut digits = String::from(escaped);
                    while chars.as_str().starts_with(|c: char| c.is_ascii_digit()) {
                        if let Some(digit) = chars.next() {
                            digits.push(digit);
                        }
                    }
                    pattern.push_str(&format!(r"(?({digits})\{digits}|)"));
                }
                'k' if extended && !in_class => {
                    if let Some((name, rest)) = chars
                        .as_str()
                        .strip_prefix('<')
                        .and_then(|s| s.split_once('>'))
                        .filter(|(name, _)| {
                            !name.is_empty()
                                && name.chars().all(|c| c.is_alphanumeric() || c == '_')
                        })
                    {
                        pattern.push_str(&format!(r"(?(<{name}>)\k<{name}>|)"));
                        chars = rest.chars();
                    } else {
                        pattern.push_str(r"\k");
                    }
                }
                'd' => pattern.push_str("[0-9]"),
                'D' => pattern.push_str("[^0-9]"),
                'w' => pattern.push_str("[a-zA-Z0-9_]"),
                'W' => pattern.push_str("[^a-zA-Z0-9_]"),
                's' => pattern.push_str(r"[\t-\r\x20\u{a0}\u{feff}\p{Zs}\u{2028}\u{2029}]"),
                'S' => pattern.push_str(r"[^\t-\r\x20\u{a0}\u{feff}\p{Zs}\u{2028}\u{2029}]"),
                'b' if in_class => pattern.push_str(r"\x08"),
                // fancy-regex does not allow disabling Unicode inline.
                // Spell the boundary with non-capturing assertions there.
                'b' if extended || folded => pattern.push_str(
                    r"(?:(?<![a-zA-Z0-9_])(?=[a-zA-Z0-9_])|(?<=[a-zA-Z0-9_])(?![a-zA-Z0-9_]))",
                ),
                'B' if extended || folded => pattern.push_str(
                    r"(?:(?<![a-zA-Z0-9_])(?![a-zA-Z0-9_])|(?<=[a-zA-Z0-9_])(?=[a-zA-Z0-9_]))",
                ),
                'b' => pattern.push_str(r"(?-u:\b)"),
                'B' => pattern.push_str(r"(?-u:\B)"),
                _ => {
                    pattern.push(ch);
                    pattern.push(escaped);
                }
            }
        } else if in_class && matches!(ch, '[' | '&' | '~') {
            // These are literals in JS classes. Escape Rust nested classes
            // and the intersection/symmetric-difference operators.
            pattern.push_str(&format!(r"\x{:02x}", ch as u32));
        } else if !in_class && ch == '.' && !dot_all {
            pattern.push_str(r"[^\r\n\x{2028}\x{2029}]");
        } else if !in_class && ch == '^' && separators {
            pattern.push_str(r"(?:^|(?<=[\r\x{2028}\x{2029}]))");
        } else if !in_class && ch == '$' && separators {
            pattern.push_str(r"(?:$|(?=[\r\x{2028}\x{2029}]))");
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

fn surrogate_pair(rest: &str) -> Option<char> {
    let high = u16::from_str_radix(rest.get(..4)?, 16).ok()?;
    let tail = rest.get(4..)?.strip_prefix(r"\u")?;
    let low = u16::from_str_radix(tail.get(..4)?, 16).ok()?;
    if !(0xd800..=0xdbff).contains(&high) || !(0xdc00..=0xdfff).contains(&low) {
        return None;
    }
    char::decode_utf16([high, low]).next()?.ok()
}
