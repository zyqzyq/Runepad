//! Additional commands over Kit's editing and selection APIs. Run regular
//! expressions on a snapshot. A stale result can never mutate another revision.
use super::*;
use component::{
    Sizable,
    button::{Button, ButtonVariants},
    h_flex,
    input::{Input, InputState},
    v_flex,
};
use std::ops::Range;

gpui_kit::actions!(runepad, [RegexFind, SelectMatches]);

pub(super) fn bind(cx: &mut App) {
    let mac = cfg!(target_os = "macos");
    cx.bind_keys([
        KeyBinding::new(
            if mac { "cmd-alt-f" } else { "ctrl-alt-f" },
            RegexFind,
            Some("Runepad"),
        ),
        KeyBinding::new(
            if mac {
                "cmd-alt-enter"
            } else {
                "ctrl-alt-enter"
            },
            SelectMatches,
            Some("Runepad"),
        ),
    ]);
}

pub(super) struct Panel {
    query: Entity<InputState>,
    replacement: Entity<InputState>,
    running: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Operation {
    Prev,
    Next,
    Select,
    Replace,
    ReplaceAll,
}

#[derive(Debug, PartialEq)]
enum Outcome {
    Select(Vec<Range<usize>>),
    Replace(Range<usize>, String),
    ReplaceAll(String, usize),
}

const MAX_SELECTIONS: usize = 1024;
const MAX_OUTPUT: usize = 32 * 1024 * 1024;
const UNKNOWN_GROUP: &str = "Unknown capture group. Use ${1}h for group 1 followed by h.";

// Use the regex engine's own interpolation rules, including $$ and braced
// names. By default it silently drops unknown references such as $1h.
fn valid_references(re: &regex::Regex, replacement: &str) -> bool {
    if !replacement.contains('$') {
        return true;
    }
    let names: std::collections::HashMap<_, _> = re
        .capture_names()
        .enumerate()
        .filter_map(|(i, name)| name.map(|n| (n, i)))
        .collect();
    let mut valid = true;
    regex_automata::util::interpolate::string(
        replacement,
        |i, _| valid &= i < re.captures_len(),
        |name| Some(names.get(name).copied().unwrap_or(usize::MAX)),
        &mut String::new(),
    );
    valid
}

fn run(
    text: &str,
    pattern: &str,
    replacement: &str,
    cursor: Range<usize>,
    op: Operation,
) -> Result<Option<Outcome>, String> {
    if pattern.is_empty() {
        return Ok(None);
    }
    let re = regex::RegexBuilder::new(pattern)
        .multi_line(true)
        .size_limit(2 << 20)
        .build()
        .map_err(|e| e.to_string())?;
    if matches!(op, Operation::Replace | Operation::ReplaceAll)
        && !valid_references(&re, replacement)
    {
        return Err(UNKNOWN_GROUP.into());
    }
    let mut selected = Vec::new();
    let mut output = String::new();
    let mut last = 0;
    let mut total = 0;
    let mut first = None;
    let mut candidate = None;
    for cap in re.captures_iter(text) {
        let Some(m) = cap.get(0) else { continue };
        let range = m.range();
        total += 1;
        if total > 200_000 {
            return Err("Too many matches. Narrow the pattern.".into());
        }
        match op {
            Operation::Select => {
                if total > MAX_SELECTIONS {
                    return Err("Limit of 1024 selections exceeded.".into());
                }
                selected.push(range);
            }
            Operation::ReplaceAll => {
                output.push_str(&text[last..m.start()]);
                expand(&cap, replacement, &mut output)?;
                last = m.end();
            }
            Operation::Prev => {
                if m.end() <= cursor.start && range != cursor {
                    candidate = Some(range.clone());
                }
                first = Some(range);
            }
            Operation::Next | Operation::Replace => {
                if op == Operation::Replace && range == cursor {
                    expand(&cap, replacement, &mut output)?;
                    return Ok(Some(Outcome::Replace(range, output)));
                }
                if m.start() >= cursor.end && range != cursor {
                    return Ok(Some(Outcome::Select(vec![range])));
                }
                first.get_or_insert(range);
            }
        }
    }
    if total == 0 {
        return Ok(None);
    }
    Ok(match op {
        Operation::Select => Some(Outcome::Select(selected)),
        Operation::ReplaceAll => {
            output.push_str(&text[last..]);
            if output.len() > MAX_OUTPUT {
                return Err("Replacement exceeds 32 MiB.".into());
            }
            Some(Outcome::ReplaceAll(output, total))
        }
        _ => candidate.or(first).map(|r| Outcome::Select(vec![r])),
    })
}

// Bound expansion before allocating, including repeated capture references.
fn expand(
    captures: &regex::Captures<'_>,
    replacement: &str,
    out: &mut String,
) -> Result<(), String> {
    let capture = captures.get(0).map_or(0, |m| m.len());
    let refs = replacement.bytes().filter(|b| *b == b'$').count();
    if capture
        .saturating_mul(refs)
        .saturating_add(replacement.len())
        > MAX_OUTPUT.saturating_sub(out.len())
    {
        return Err("Replacement exceeds 32 MiB.".into());
    }
    captures.expand(replacement, out);
    Ok(())
}

impl Workspace {
    pub(super) fn select_matches(&mut self, w: &mut Window, cx: &mut Cx) {
        if self.composing(cx) {
            return;
        }
        if self.regex.is_some() {
            return self.regex_action(Operation::Select, w, cx);
        }
        let editor = self.tabs[self.layout.active].editor.clone();
        let ranges = editor.read(cx).search_session().matcher.matched_ranges();
        if ranges.is_empty() || ranges.len() > MAX_SELECTIONS {
            self.warn(
                self.tr(
                    "请先查找，最多同时选择 1024 处。",
                    "Find first. Select up to 1024 matches.",
                )
                .into(),
                cx,
            );
            return;
        }
        editor.update(cx, |s, cx| {
            s.close_search(cx);
            s.set_selections(ranges.iter().cloned().map(|r| (r, false)).collect(), cx);
            s.focus_handle(cx).focus(w, cx);
        });
    }

    pub(super) fn show_regex(&mut self, w: &mut Window, cx: &mut Cx) {
        if self.composing(cx) {
            return;
        }
        let editor = self.tabs[self.layout.active].editor.clone();
        let query = self.tr(
            "正则表达式 · (?i) 忽略大小写",
            "Regular expression · (?i) ignore case",
        );
        let replace = self.tr("替换为 · $1 表示捕获组", "Replace with · $1 for a capture");
        editor.update(cx, |s, cx| s.close_search(cx));
        let panel = self.regex.get_or_insert_with(|| Panel {
            query: cx.new(|cx| InputState::new(w, cx).placeholder(query)),
            replacement: cx.new(|cx| InputState::new(w, cx).placeholder(replace)),
            running: false,
        });
        panel.query.update(cx, |s, cx| {
            s.focus_handle(cx).focus(w, cx);
            s.select_all(w, cx);
        });
        cx.notify();
    }

    fn hide_regex(&mut self, w: &mut Window, cx: &mut Cx) {
        self.regex = None;
        self.tabs[self.layout.active]
            .editor
            .focus_handle(cx)
            .focus(w, cx);
        cx.notify();
    }

    fn regex_action(&mut self, op: Operation, w: &mut Window, cx: &mut Cx) {
        let Some(panel) = self.regex.as_ref() else {
            return;
        };
        if panel.running
            || self.composing(cx)
            || panel.query.read(cx).is_composing()
            || panel.replacement.read(cx).is_composing()
        {
            return;
        }
        let query = panel.query.read(cx).value();
        let replacement = panel.replacement.read(cx).value();
        let token = panel.query.entity_id();
        let tab = &self.tabs[self.layout.active];
        let (id, rev) = (tab.id, tab.revision);
        let editor = tab.editor.read(cx);
        let rope = editor.text().clone();
        let cursor = editor.selected_range();
        if let Some(panel) = &mut self.regex {
            panel.running = true;
        }
        let work_query = query.clone();
        let work_replacement = replacement.clone();
        let original = cursor.clone();
        let work = cx.background_spawn(async move {
            run(
                &rope.to_string(),
                &work_query,
                &work_replacement,
                original,
                op,
            )
        });
        cx.spawn_in(w, async move |weak, cx| {
            let result = work.await;
            let _ = weak.update_in(cx, |s, w, cx| {
                let Some(panel) = s.regex.as_mut().filter(|p| p.query.entity_id() == token) else {
                    return;
                };
                panel.running = false;
                cx.notify();
                if panel.query.read(cx).value() != query
                    || panel.replacement.read(cx).value() != replacement
                    || panel.query.read(cx).is_composing()
                    || panel.replacement.read(cx).is_composing()
                {
                    return;
                }
                let tab = &s.tabs[s.layout.active];
                if tab.id != id
                    || tab.revision != rev
                    || s.composing(cx)
                    || tab.editor.read(cx).selected_range() != cursor
                {
                    return;
                }
                let editor = tab.editor.clone();
                s.notice = None;
                match result {
                    Err(err) if err == UNKNOWN_GROUP => s.warn(
                        s.tr(
                            "捕获组不存在。要在第 1 组后加 h，请写 ${1}h。",
                            UNKNOWN_GROUP,
                        )
                        .into(),
                        cx,
                    ),
                    Err(err) => s.warn(err, cx),
                    Ok(None) => s.warn(s.tr("未找到匹配项", "No matches").into(), cx),
                    Ok(Some(result)) => editor.update(cx, |state, cx| match result {
                        Outcome::Select(ranges) => {
                            state.set_selections(
                                ranges.into_iter().map(|r| (r, false)).collect(),
                                cx,
                            );
                            if op == Operation::Select {
                                s.regex = None;
                                state.focus_handle(cx).focus(w, cx);
                            }
                        }
                        Outcome::Replace(range, text) => {
                            state.set_selected_range(range, cx);
                            state.replace(text, w, cx);
                        }
                        Outcome::ReplaceAll(text, count) => {
                            state.replace_all(text, w, cx);
                            s.notice = Some(format!("{} · {count}", s.tr("已替换", "Replaced")));
                        }
                    }),
                }
            });
        })
        .detach();
    }

    pub(super) fn regex_bar(&self, panel: &Panel, cx: &mut Cx) -> impl IntoElement {
        let button = |id: &'static str, label: &'static str, op| {
            Button::new(id)
                .small()
                .ghost()
                .label(label)
                .on_click(cx.listener(move |s, _, w, cx| s.regex_action(op, w, cx)))
        };
        let input = |id: &'static str, field: &Entity<InputState>| {
            div()
                .flex_1()
                .min_w_0()
                .child(Input::new(field).id(id).small())
        };
        v_flex()
            .px_2()
            .py_1()
            .gap_1()
            .border_b_1()
            .border_color(cx.theme().border)
            .on_key_down(cx.listener(|s, e: &KeyDownEvent, w, cx| {
                if let Some(p) = &s.regex
                    && (p.query.read(cx).is_composing() || p.replacement.read(cx).is_composing())
                {
                    return;
                }
                match e.keystroke.key.as_str() {
                    "escape" => s.hide_regex(w, cx),
                    "enter" => s.regex_action(
                        if e.keystroke.modifiers.shift {
                            Operation::Prev
                        } else {
                            Operation::Next
                        },
                        w,
                        cx,
                    ),
                    _ => (),
                }
            }))
            .child(
                h_flex()
                    .gap_1()
                    .child(if panel.running { "…" } else { ".*" })
                    .child(input("rx-query", &panel.query))
                    .child(button(
                        "rx-prev",
                        self.tr("上一个", "Previous"),
                        Operation::Prev,
                    ))
                    .child(button(
                        "rx-next",
                        self.tr("下一个", "Next"),
                        Operation::Next,
                    ))
                    .child(button(
                        "rx-select",
                        self.tr("全选匹配", "Select All"),
                        Operation::Select,
                    ))
                    .child(
                        ui::tool("rx-close", "x", self.tr("关闭", "Close"))
                            .on_click(cx.listener(|s, _, w, cx| s.hide_regex(w, cx))),
                    ),
            )
            .child(
                h_flex()
                    .gap_1()
                    .child(input("rx-replacement", &panel.replacement))
                    .child(button(
                        "rx-replace",
                        self.tr("替换选中", "Replace Selected"),
                        Operation::Replace,
                    ))
                    .child(button(
                        "rx-all",
                        self.tr("全部替换", "Replace All"),
                        Operation::ReplaceAll,
                    )),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{Operation::*, Outcome, run};
    #[test]
    fn unicode_and_wrap() {
        let text = "中文 1 中";
        for op in [Next, Prev] {
            let Some(Outcome::Select(ranges)) = run(text, "中", "", 0..3, op).unwrap() else {
                panic!("expected one selection");
            };
            assert_eq!(ranges.len(), 1);
            assert_eq!(ranges[0], 9..12);
        }
        assert_eq!(
            run(text, "中", "", 0..3, Select).unwrap(),
            Some(Outcome::Select(vec![0..3, 9..12]))
        );
    }
    #[test]
    fn captures_and_limits() {
        for replacement in ["$1h", "$2", "${missing}"] {
            assert!(run("07", "(07)", replacement, 0..2, ReplaceAll).is_err());
        }
        assert_eq!(
            run("07", "(?P<hour>07)", "$$${hour}h", 0..2, Replace).unwrap(),
            Some(Outcome::Replace(0..2, "$07h".into()))
        );
        assert_eq!(
            run("a1 中3", r"(\w)(\d)", "$2$1", 0..0, ReplaceAll).unwrap(),
            Some(Outcome::ReplaceAll("1a 3中".into(), 2))
        );
        assert_eq!(
            run("abc", "b", "β", 1..2, Replace).unwrap(),
            Some(Outcome::Replace(1..2, "β".into()))
        );
        assert!(run("abc", "(", "", 0..0, Next).is_err());
        assert!(run(&"x".repeat(1025), "x", "", 0..0, Select).is_err());
    }
}
