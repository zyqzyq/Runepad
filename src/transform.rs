//! Explicit, local text commands. The worker transforms an immutable snapshot;
//! only a still-current editor may accept the result as one undoable edit.
mod ops;
#[cfg(all(test, feature = "ui-tests"))]
mod ui_tests;

use super::*;
use component::{
    WindowExt, h_flex,
    input::{Input, InputState, RopeExt},
    menu::{PopupMenu, PopupMenuItem},
    v_flex,
};
use ops::{Error, LIMIT, Op};
use std::ops::Range;

type Selections = Vec<(Range<usize>, bool)>;
type Label = (&'static str, &'static str);
type Group = (Label, &'static [(Op, Label)]);

const GROUPS: &[Group] = {
    use Op::*;
    &[
        (
            ("JSON", "JSON"),
            &[
                (Pretty, ("格式化 JSON", "Format JSON")),
                (Compact, ("压缩 JSON", "Minify JSON")),
                (Validate, ("校验 JSON", "Validate JSON")),
            ],
        ),
        (
            ("行操作", "Lines"),
            &[
                (Sort, ("升序排列", "Sort Ascending")),
                (Descending, ("降序排列", "Sort Descending")),
                (Natural, ("自然排序", "Natural Sort")),
                (Reverse, ("反转行顺序", "Reverse Lines")),
                (Dedup, ("去重并保持顺序", "Remove Duplicates in Place")),
                (
                    Duplicates,
                    ("仅保留重复项（各一行）", "Keep Duplicates Once"),
                ),
                (RemoveBlank, ("删除空白行", "Remove Blank Lines")),
                (
                    CollapseBlank,
                    ("合并连续空白行", "Collapse Repeated Blank Lines"),
                ),
                (
                    IndentTabs,
                    ("行首缩进转为制表符", "Convert Indentation to Tabs"),
                ),
                (
                    IndentSpaces,
                    ("行首缩进转为空格", "Convert Indentation to Spaces"),
                ),
                (Trim, ("清除行首尾空白", "Trim Both Ends")),
                (TrimEnd, ("清除行尾空白", "Trim Trailing Whitespace")),
                (Affix, ("添加前后缀…", "Add Prefix and Suffix…")),
                (Join, ("合并为一行…", "Join Lines…")),
            ],
        ),
        (
            ("文本转换", "Convert Text"),
            &[
                (Upper, ("转为大写", "Uppercase")),
                (Lower, ("转为小写", "Lowercase")),
                (Base64, ("Base64 编码", "Encode Base64")),
                (FromBase64, ("Base64 解码", "Decode Base64")),
                (Url, ("URL 组件编码", "Encode URL Component")),
                (FromUrl, ("URL 组件解码", "Decode URL Component")),
                (Unicode, ("Unicode 转义", "Escape Unicode")),
                (FromUnicode, ("还原 Unicode 转义", "Unescape Unicode")),
            ],
        ),
        (
            ("列编辑", "Columns"),
            &[
                (
                    Rectangle,
                    ("将选区转为矩形", "Convert Selection to Rectangle"),
                ),
                (Number, ("插入数字序列…", "Insert Number Sequence…")),
            ],
        ),
    ]
};

pub(super) fn tool_labels() -> impl Iterator<Item = Label> {
    GROUPS
        .iter()
        .flat_map(|(_, items)| items.iter().map(|(_, label)| *label))
}

pub(super) fn menu(
    mut menu: PopupMenu,
    w: &mut Window,
    cx: &mut Context<PopupMenu>,
    weak: &WeakEntity<Workspace>,
    target: (usize, u64),
    english: bool,
) -> PopupMenu {
    let label = move |(zh, en): Label| if english { en } else { zh };
    for &(group, items) in GROUPS {
        let owner = weak.clone();
        menu = menu.submenu(label(group), w, cx, move |mut menu, _, _| {
            for &(op, name) in items {
                let owner = owner.clone();
                let title = label(name);
                menu = menu.item(PopupMenuItem::new(title).on_click(move |_, w, cx| {
                    let _ = owner.update(cx, |s, cx| s.transform(target, op, title, w, cx));
                }));
            }
            menu.scrollable(true)
        });
    }
    menu
}

#[derive(Clone)]
struct Request {
    target: (usize, u64),
    serial: u64,
    discard: u64,
    selections: Selections,
    op: Op,
}

impl Request {
    fn valid(&self, s: &Workspace, cx: &App) -> bool {
        !s.loading
            && !s.native_dialog
            && !s.file_action
            && !s.explore.visible()
            && s.navigator.is_none()
            && !s.composing(cx)
            && s.tabs.get(s.layout.active).is_some_and(|t| {
                self.target == (t.id, t.revision)
                    && t.transform_request == self.serial
                    && t.discard_generation == self.discard
                    && !t.placeholder()
                    && t.editor.read(cx).is_editable()
                    && self.selections == t.editor.read(cx).selections()
            })
    }

    fn run(self, args: [String; 2], s: &Workspace, w: &mut Window, cx: &mut Cx) {
        if !self.valid(s, cx) {
            return;
        }
        let tab = &s.tabs[s.layout.active];
        let text = tab.editor.read(cx).text().clone();
        let marks = if self.op.filters_lines() {
            tab.tools.bookmark_rows()
        } else {
            Vec::new()
        };
        let tab_size = s.layout.tab_size.unwrap_or(4).clamp(1, 8);
        let task = cx.background_spawn(async move {
            let result = compute(&text, self.op, &self.selections, &args, tab_size, marks);
            (self, result)
        });
        cx.spawn_in(w, async move |weak, cx| {
            let (request, result) = task.await;
            let _ = weak.update_in(cx, |s, w, cx| {
                if !request.valid(s, cx) || w.has_active_dialog(cx) {
                    return;
                }
                let editor = s.tabs[s.layout.active].editor.clone();
                match result {
                    Err(e) => s.warn(error(s, e), cx),
                    Ok(Outcome::Valid) => s.warn(s.tr("JSON 格式正确。", "Valid JSON.").into(), cx),
                    Ok(Outcome::Unchanged) => {
                        s.warn(s.tr("内容未变化。", "Already up to date.").into(), cx)
                    }
                    Ok(Outcome::Select(ranges)) => {
                        editor.update(cx, |state, cx| state.set_selections(ranges, cx));
                        editor.focus_handle(cx).focus(w, cx);
                    }
                    Ok(Outcome::Replace {
                        value,
                        selections,
                        span,
                        mut marks,
                    }) => {
                        editor.update(cx, |state, cx| {
                            let scroll = state.scroll_offset();
                            let y = state.scroll_y_f64();
                            let len = value.len();
                            if span.len() == state.text().len() {
                                state.replace_all(value, w, cx);
                            } else if request.selections.len() == 1
                                && span == state.selected_range()
                            {
                                state.replace(value, w, cx);
                            } else {
                                // A complete-line or column edit can span more than
                                // the primary selection. Keep the rest of the buffer,
                                // its folds and tracked bookmarks untouched.
                                let utf16 = state.text().offset_to_offset_utf16(span.start)
                                    ..state.text().offset_to_offset_utf16(span.end);
                                state.set_selected_range_with_direction(
                                    state.selected_range(),
                                    state.is_selection_reversed(),
                                    cx,
                                );
                                state.replace_text_in_range(Some(utf16), &value, w, cx);
                            }
                            if !marks.is_empty() {
                                let last = state.text().lines_len() - 1;
                                for (_, target) in &mut marks {
                                    *target = (*target).min(last);
                                }
                                s.tabs[s.layout.active]
                                    .tools
                                    .map_bookmarks(span, len, marks);
                            }
                            state.set_selections(selections, cx);
                            state.set_scroll_offset(scroll, cx);
                            state.set_scroll_y_f64(y, cx);
                        });
                    }
                }
            });
        })
        .detach();
    }
}

impl Workspace {
    pub(super) fn invoke_tool(&mut self, key: &str, w: &mut Window, cx: &mut Cx) {
        if let Some(&(op, (zh, en))) = GROUPS
            .iter()
            .flat_map(|(_, items)| items.iter())
            .find(|(_, (_, name))| *name == key)
            && let Some(t) = self.tabs.get(self.layout.active)
        {
            self.transform((t.id, t.revision), op, self.tr(zh, en), w, cx);
        }
    }

    fn transform(
        &mut self,
        target: (usize, u64),
        op: Op,
        title: &'static str,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        if self.loading
            || self.native_dialog
            || self.file_action
            || self.explore.visible()
            || self.navigator.is_some()
            || self.composing(cx)
            || w.has_active_dialog(cx)
        {
            return;
        }
        let Some(tab) = self.tabs.get_mut(self.layout.active) else {
            return;
        };
        if (tab.id, tab.revision) != target
            || tab.placeholder()
            || !tab.editor.read(cx).is_editable()
        {
            return;
        }
        tab.transform_request += 1;
        let request = Request {
            target,
            serial: tab.transform_request,
            discard: tab.discard_generation,
            selections: tab.editor.read(cx).selections(),
            op,
        };
        let multiple = request.selections.len() > 1;
        if multiple && op != Op::Number {
            return self.warn(error(self, Error::Multiple), cx);
        }
        let (names, defaults) = match op {
            Op::Affix => (
                [self.tr("行首", "Prefix"), self.tr("行尾", "Suffix")],
                ["", ""],
            ),
            Op::Join => ([self.tr("分隔符", "Separator"), ""], [", ", ""]),
            Op::Number => (
                [self.tr("起始值", "Start"), self.tr("步长", "Step")],
                ["1", "1"],
            ),
            _ => return request.run(Default::default(), self, w, cx),
        };
        let scope = if multiple {
            self.tr(
                "按文档顺序将数字插入各光标处，替换各自的选区。",
                "Replace each selection or insert at each caret in document order.",
            )
        } else if request.selections.iter().any(|(r, _)| !r.is_empty()) {
            self.tr(
                "应用于选区所在的完整行。",
                "Apply to the complete selected lines.",
            )
        } else {
            self.tr(
                "未选择文本，将应用于整个文档。",
                "No selection. Apply to the whole document.",
            )
        };
        let ok = self.tr("应用", "Apply");
        let cancel = self.tr("取消", "Cancel");
        let fields = defaults.map(|value| cx.new(|cx| InputState::new(w, cx).default_value(value)));
        let owner = cx.weak_entity();
        w.open_alert_dialog(cx, move |dialog, _, _| {
            let mut body = v_flex().gap_2();
            for (name, field) in names.into_iter().zip(&fields) {
                if !name.is_empty() {
                    body = body.child(
                        h_flex().gap_2().child(div().w(px(90.)).child(name)).child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(Input::new(field).aria_label(name)),
                        ),
                    );
                }
            }
            let owner = owner.clone();
            let request = request.clone();
            let inputs = fields.clone();
            let cancel_fields = fields.clone();
            dialog
                .confirm()
                .centered()
                .width(px(380.))
                .title(title)
                .description(scope)
                .child(body)
                .ok_text(ok)
                .cancel_text(cancel)
                .on_cancel(move |_, _, cx| !cancel_fields.iter().any(|f| f.read(cx).is_composing()))
                .on_ok(move |_, w, cx| {
                    if inputs.iter().any(|f| f.read(cx).is_composing()) {
                        return false;
                    }
                    let args = inputs.each_ref().map(|f| f.read(cx).value().to_string());
                    let _ = owner.update(cx, |s, cx| request.clone().run(args, s, w, cx));
                    true
                })
        });
    }
}

fn error(s: &Workspace, e: Error) -> String {
    match e {
        Error::Json(line, column) => {
            return format!(
                "{} · {line}:{column}",
                s.tr("JSON 语法错误", "Invalid JSON")
            );
        }
        Error::Size => s.tr(
            "操作超过 32 MiB，请缩小选区。",
            "Operation exceeds 32 MiB. Select less text.",
        ),
        Error::Lines => s.tr(
            "一次最多处理 100 万行。",
            "Process at most 1,000,000 lines at once.",
        ),
        Error::Sequence => s.tr(
            "起始值、步长和结果需为 64 位整数。",
            "Start, step and results must be 64-bit integers.",
        ),
        Error::Base64 => s.tr("Base64 格式无效。", "Invalid Base64."),
        Error::Url => s.tr("URL 百分号转义无效。", "Invalid percent escape."),
        Error::Unicode => s.tr("Unicode 转义无效。", "Invalid Unicode escape."),
        Error::Binary => s.tr(
            "解码结果含有无效的 UTF-8 字节或无法保存的控制字符。",
            "Decoded text contains invalid UTF-8 or unsupported control characters.",
        ),
        Error::Rectangle => s.tr(
            "请跨行选择矩形的两个对角。",
            "Select opposite corners on different lines.",
        ),
        Error::TooManySelections => s.tr(
            "列编辑最多处理 1024 处。",
            "Column edits support up to 1,024 selections.",
        ),
        Error::Multiple => s.tr(
            "请仅保留一个选区后重试。",
            "Use a single selection for this operation.",
        ),
    }
    .into()
}

#[derive(Debug)]
enum Outcome {
    Valid,
    Unchanged,
    Select(Selections),
    Replace {
        value: String,
        selections: Selections,
        span: Range<usize>,
        marks: Vec<(usize, usize)>,
    },
}

fn compute(
    text: &Rope,
    op: Op,
    selections: &Selections,
    args: &[String; 2],
    indent: usize,
    bookmarks: Vec<usize>,
) -> Result<Outcome, Error> {
    let [(range, reversed)] = selections.as_slice() else {
        return if op == Op::Number && !selections.is_empty() {
            number_carets(text, selections, args)
        } else {
            Err(Error::Multiple)
        };
    };
    if op == Op::Rectangle {
        return rectangle(text, range, *reversed, indent);
    }
    let span = if range.is_empty() {
        0..text.len()
    } else if op.whole_lines() {
        let start = text.offset_to_point(range.start).row;
        let end = text.offset_to_point(range.end);
        text.line_start_offset(start)
            ..text.line_start_offset(end.row + usize::from(end.column != 0))
    } else {
        range.clone()
    };
    if span.len() > LIMIT {
        return Err(Error::Size);
    }
    let input = text.slice(span.clone()).to_string();
    let first = text.offset_to_point(span.start).row;
    let end = text.offset_to_point(span.end);
    let selected = first..end.row + usize::from(end.column != 0);
    let mut marks: Vec<_> = bookmarks
        .into_iter()
        .filter(|row| selected.contains(row))
        .map(|row| (row - first, 0))
        .collect();
    let value = op.apply(&input, args, indent, &mut marks)?;
    for (from, to) in &mut marks {
        *from += first;
        *to += first;
    }
    if op == Op::Validate {
        return Ok(Outcome::Valid);
    }
    if input == value {
        return Ok(Outcome::Unchanged);
    }
    let after = if range.is_empty() {
        let caret = value.floor_char_boundary(range.start.min(value.len()));
        caret..caret
    } else {
        span.start..span.start + value.len()
    };
    Ok(Outcome::Replace {
        value,
        selections: vec![(after, *reversed)],
        span,
        marks,
    })
}

fn number_carets(
    text: &Rope,
    selections: &Selections,
    args: &[String; 2],
) -> Result<Outcome, Error> {
    if selections.len() > 1024 {
        return Err(Error::TooManySelections);
    }
    let mut sorted: Vec<_> = selections.iter().enumerate().collect();
    sorted.sort_by_key(|(_, (range, _))| range.start);
    let start = sorted.first().ok_or(Error::Multiple)?.1.0.start;
    let end = sorted.last().ok_or(Error::Multiple)?.1.0.end;
    if end - start > LIMIT {
        return Err(Error::Size);
    }
    let mut value = String::new();
    let mut cursor = start;
    let mut mapped = selections.clone();
    for (i, (original, (range, _))) in sorted.into_iter().enumerate() {
        value.push_str(&text.slice(cursor..range.start).to_string());
        value.push_str(&ops::sequence(args, i)?.to_string());
        let at = start + value.len();
        mapped[original] = (at..at, false);
        cursor = range.end;
    }
    if value.len() > LIMIT {
        return Err(Error::Size);
    }
    if end - start == value.len() && text.slice(start..end) == value.as_str() {
        return Ok(Outcome::Unchanged);
    }
    Ok(Outcome::Replace {
        value,
        selections: mapped,
        span: start..end,
        marks: Vec::new(),
    })
}

fn rectangle(
    text: &Rope,
    r: &Range<usize>,
    reversed: bool,
    tab_size: usize,
) -> Result<Outcome, Error> {
    let top = text.offset_to_point(r.start).row;
    let bottom = text.offset_to_point(r.end).row;
    if top == bottom {
        return Err(Error::Rectangle);
    }
    if bottom - top >= 1024 {
        return Err(Error::TooManySelections);
    }
    if text.line_start_offset(bottom + 1) - text.line_start_offset(top) > LIMIT {
        return Err(Error::Size);
    }
    let column = |row, at| {
        ops::width(
            &text.slice(text.line_start_offset(row)..at).to_string(),
            tab_size,
        )
    };
    let a = column(top, r.start);
    let b = column(bottom, r.end);
    let mut ranges = Vec::new();
    for row in top..=bottom {
        let start = text.line_start_offset(row);
        let s = text.slice_line(row).to_string();
        let lo = start + ops::offset(&s, a.min(b), tab_size);
        let hi = start + ops::offset(&s, a.max(b), tab_size);
        ranges.push((lo..hi, (a > b) != reversed));
    }
    if !reversed {
        ranges.rotate_right(1);
    }
    Ok(Outcome::Select(ranges))
}
