// Only track the flags that affect our translations of dot and anchors.
// Leave the modifier grammar and any diagnostics to the regex compiler.
#[derive(Clone, Copy)]
struct Flags {
    dot_all: bool,
    multiline: bool,
}

impl Flags {
    fn group(self, rest: &str) -> (Self, Self) {
        let Some(modifiers) = rest.strip_prefix('?') else {
            return (self, self);
        };
        let mut flags = self;
        let mut enabled = true;
        for c in modifiers.chars() {
            match c {
                's' => flags.dot_all = enabled,
                'm' => flags.multiline = enabled,
                'i' | 'x' | 'u' | 'U' | 'R' => (),
                '-' => enabled = false,
                ':' => return (flags, self),
                ')' => return (flags, flags),
                _ => break,
            }
        }
        (self, self)
    }
}

// JS allows '$' in named groups. Give those groups collision-free identifiers
// in both Rust engines, then expose the original names to replacement parsing.
#[derive(Default)]
pub(super) struct GroupNames<'a> {
    aliases: Vec<(&'a str, String)>,
    next: usize,
}

impl<'a> GroupNames<'a> {
    fn encode(&mut self, query: &str, name: &'a str) -> &str {
        if !name.contains('$') {
            return name;
        }
        if let Some(i) = self.aliases.iter().position(|(source, _)| *source == name) {
            return &self.aliases[i].1;
        }
        loop {
            let alias = format!("js_capture_{}", self.next);
            self.next += 1;
            if !query.contains(&alias) {
                let i = self.aliases.len();
                self.aliases.push((name, alias));
                return &self.aliases[i].1;
            }
        }
    }

    pub(super) fn original<'b>(&self, name: &'b str) -> &'b str
    where
        'a: 'b,
    {
        self.aliases
            .iter()
            .find(|(_, alias)| alias == name)
            .map_or(name, |(source, _)| *source)
    }
}

fn identifier(name: &str) -> bool {
    name.starts_with(|c: char| c.is_alphabetic() || matches!(c, '_' | '$'))
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '$'))
}

// In a /u character class, a range consumes both endpoints. A dash at
// the start or just after a range is itself a possible range endpoint.
#[derive(Clone, Copy, PartialEq)]
enum Class {
    Outside,
    Start,
    Atom,
    RangeEnd,
}

// The WebView ran RegExp with the u flag. JS shorthand word and digit classes
// still use ASCII, whereas Rust makes both Unicode by default. Keep escaped
// backslashes intact, including those inside bracket expressions.
pub(super) fn translate<'a>(
    query: &'a str,
    extended: bool,
    separators: bool,
    folded: bool,
    names: &mut GroupNames<'a>,
) -> String {
    let mut flags = Flags {
        dot_all: false,
        multiline: true,
    };
    let mut groups = Vec::new();
    let mut pattern = String::with_capacity(query.len());
    let mut chars = query.chars();
    let mut class = Class::Outside;
    while let Some(ch) = chars.next() {
        let in_class = class != Class::Outside;
        if in_class && ch != ']' {
            if ch == '-' && class == Class::Atom && !chars.as_str().starts_with(']') {
                pattern.push('-');
                class = Class::RangeEnd;
                continue;
            }
            class = if class == Class::RangeEnd {
                Class::Start
            } else {
                Class::Atom
            };
        }
        if ch == '\\' {
            let Some(escaped) = chars.next() else {
                pattern.push(ch);
                break;
            };
            match escaped {
                '/' => pattern.push('/'),
                '0' if !chars.as_str().starts_with(|c: char| c.is_ascii_digit()) => {
                    pattern.push_str(r"\x00")
                }
                'c' if chars
                    .as_str()
                    .starts_with(|c: char| c.is_ascii_alphabetic()) =>
                {
                    if let Some(letter) = chars.next() {
                        pattern.push_str(&format!(r"\x{:02x}", (letter as u8) & 31));
                    }
                }
                'u' | 'x' => {
                    // A pair of escaped UTF-16 surrogates denotes one scalar
                    // under /u. Rust rejects the halves as individual escapes.
                    let rest = chars.as_str();
                    if escaped == 'u'
                        && let Some(ch) = surrogate_pair(rest)
                    {
                        chars.nth(9);
                        pattern.push(ch);
                    } else {
                        pattern.push(ch);
                        pattern.push(escaped);
                        // Consume the rest of a hex escape as part of this
                        // atom, including when it finishes a range.
                        if in_class {
                            let width = if escaped == 'u' { 4 } else { 2 };
                            let tail = if rest.starts_with('{') {
                                rest.find('}').and_then(|i| rest.get(..=i))
                            } else {
                                rest.get(..width)
                                    .filter(|s| s.bytes().all(|c| c.is_ascii_hexdigit()))
                            };
                            if let Some(tail) = tail {
                                pattern.push_str(tail);
                                chars = rest[tail.len()..].chars();
                            }
                        }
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
                        .filter(|(name, _)| identifier(name))
                    {
                        let name = names.encode(query, name);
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
        } else if in_class && matches!(ch, '[' | '&' | '~' | '-') {
            // These are literals in JS classes. Escape Rust nested classes
            // and the intersection/symmetric-difference operators.
            pattern.push_str(&format!(r"\x{:02x}", ch as u32));
        } else if !in_class && ch == '(' {
            let (inner, after) = flags.group(chars.as_str());
            groups.push(after);
            flags = inner;
            pattern.push(ch);
            if let Some((name, rest)) = chars
                .as_str()
                .strip_prefix("?<")
                .and_then(|s| s.split_once('>'))
                .filter(|(name, _)| name.contains('$') && identifier(name))
            {
                pattern.push_str("?<");
                pattern.push_str(names.encode(query, name));
                pattern.push('>');
                chars = rest.chars();
            }
        } else if !in_class && ch == ')' {
            flags = groups.pop().unwrap_or(flags);
            pattern.push(ch);
        } else if !in_class && ch == '.' && !flags.dot_all {
            pattern.push_str(r"[^\r\n\x{2028}\x{2029}]");
        } else if !in_class && ch == '^' && separators && flags.multiline {
            pattern.push_str(r"(?:^|(?<=[\r\x{2028}\x{2029}]))");
        } else if !in_class && ch == '$' && separators && flags.multiline {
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
                class = Class::Start;
                if chars.as_str().starts_with('^') {
                    chars.next();
                    pattern.push_str("[^");
                    continue;
                }
            } else if ch == ']' {
                class = Class::Outside;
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
