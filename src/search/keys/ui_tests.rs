use super::*;
use std::ops::Range;

fn select(app: &Fixture, cx: &mut TestAppContext, ranges: &[Range<usize>]) {
    cx.update(|cx| {
        let view = app.view.read(cx);
        let editor = view.tabs[view.layout.active].editor.clone();
        editor.update(cx, |s, cx| {
            s.set_selections(ranges.iter().cloned().map(|r| (r, false)).collect(), cx);
        });
    });
    app.render(cx);
}

#[gpui_kit::test]
fn tab_in_middle_indents_current_line(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, "a中文z\nnext");
    app.key(cx, "right");
    app.key(cx, "tab");
    assert_eq!(app.text(cx), "    a中文z\nnext");
    assert_eq!(app.selections(cx), vec![5..5]);
    app.key(cx, "shift-tab");
    assert_eq!(app.text(cx), "a中文z\nnext");
}

#[gpui_kit::test]
fn whole_line_paste_uses_row_start_and_checks_clipboard_metadata(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, "行\nab");
    app.shortcut(cx, "c");
    app.key(cx, "down");
    app.key(cx, "right");
    app.shortcut(cx, "v");
    assert_eq!(app.text(cx), "行\n行\nab");
    assert_eq!(app.selections(cx), vec![9..9]);
    app.shortcut(cx, "z");
    assert_eq!(app.text(cx), "行\nab");
    cx.update(|cx| cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string("行".to_owned())));
    app.key(cx, "home");
    app.key(cx, "right");
    app.shortcut(cx, "v");
    assert_eq!(app.text(cx), "行\na行b");
}

#[gpui_kit::test]
fn shift_page_preserves_anchor_and_utf8_boundaries(cx: &mut TestAppContext) {
    let initial = "🙂中\nabc\n".repeat(300);
    let app = Fixture::new(cx, &initial);
    app.key(cx, "right");
    app.key(cx, "shift-pagedown");
    let range = app.selections(cx)[0].clone();
    assert_eq!(range.start, 4);
    assert!(range.end > 4 && range.end < initial.len() && initial.is_char_boundary(range.end));
    app.key(cx, "shift-pageup");
    let back = app.selections(cx)[0].clone();
    assert!(back.end < range.end);
    assert!(back.start == 4 || back.end == 4);
}

#[gpui_kit::test]
fn multi_line_edits_are_single_transactions(cx: &mut TestAppContext) {
    let initial = "a a\nb\na\nz";
    let app = Fixture::new(cx, initial);
    select(&app, cx, &[0..1, 2..3, 6..7]);
    app.key(cx, "alt-shift-down");
    assert_eq!(app.text(cx), "a a\na a\nb\na\na\nz");
    assert_eq!(app.selections(cx), vec![4..5, 6..7, 12..13]);
    app.shortcut(cx, "z");
    assert_eq!(app.text(cx), initial);
    select(&app, cx, &[0..0, 6..6]);
    app.key(cx, "alt-down");
    assert_eq!(app.text(cx), "b\na a\nz\na");
    app.shortcut(cx, "z");
    assert_eq!(app.text(cx), initial);
    select(&app, cx, &[0..0, 6..6]);
    app.shortcut(cx, "enter");
    assert_eq!(app.text(cx), "a a\n\nb\na\n\nz");
    app.shortcut(cx, "z");
    assert_eq!(app.text(cx), initial);
}

#[gpui_kit::test]
fn multiple_comments_and_syntax_indents_are_atomic(cx: &mut TestAppContext) {
    let initial = "{\na();\n\nbbb();\n}";
    let app = Fixture::with_tab(
        cx,
        Document {
            path: Some("test.js".into()),
            ..Default::default()
        },
        Some(initial.to_owned()),
    );
    select(&app, cx, &[2..3, 8..11]);
    app.shortcut(cx, "/");
    assert_eq!(app.text(cx), "{\n// a();\n\n// bbb();\n}");
    app.shortcut(cx, "z");
    assert_eq!(app.text(cx), initial);
    select(&app, cx, &[2..3, 8..11]);
    app.key(cx, "alt-shift-a");
    assert_eq!(app.text(cx), "{\n/* a */();\n\n/* bbb */();\n}");
    app.shortcut(cx, "z");
    assert_eq!(app.text(cx), initial);
    select(&app, cx, &[2..3, 8..11]);
    app.shortcut(cx, "alt-\\");
    assert_eq!(app.text(cx), "{\n    a();\n\n    bbb();\n}");
    app.shortcut(cx, "z");
    assert_eq!(app.text(cx), initial);
}

fn language_doc(cx: &mut TestAppContext, path: &str, text: &str) -> Fixture {
    Fixture::with_tab(
        cx,
        Document {
            path: Some(path.into()),
            ..Default::default()
        },
        Some(text.to_owned()),
    )
}

#[gpui_kit::test]
fn python_reindent_preserves_blocks_and_multiline_string(cx: &mut TestAppContext) {
    let initial = "def f():\n  if x:\n   print('ok')\n  else:\n   return '''a\n b\n  c'''";
    let app = language_doc(cx, "test.py", initial);
    app.shortcut(cx, "a");
    app.shortcut(cx, "alt-\\");
    assert_eq!(
        app.text(cx),
        "def f():\n    if x:\n        print('ok')\n    else:\n        return '''a\n b\n  c'''"
    );
    app.shortcut(cx, "z");
    assert_eq!(app.text(cx), initial);
}

#[gpui_kit::test]
fn python_reindent_refuses_changed_block_membership(cx: &mut TestAppContext) {
    let initial = "if x:\n  if y:\n    pass\n  work()";
    let app = language_doc(cx, "test.py", initial);
    let at = initial.len();
    select(&app, cx, std::slice::from_ref(&(at..at)));
    app.shortcut(cx, "alt-\\");
    assert_eq!(app.text(cx), initial);
}

#[gpui_kit::test]
fn yaml_reindent_aligns_flow_and_sequence_and_keeps_literal(cx: &mut TestAppContext) {
    let initial = "a:\n  - hello\n  - world\nb: [\n  1,\n  2\n]\nc: |\n  x\n   y";
    let app = language_doc(cx, "test.yaml", initial);
    app.shortcut(cx, "a");
    app.shortcut(cx, "alt-\\");
    assert_eq!(
        app.text(cx),
        "a:\n- hello\n- world\nb: [\n    1,\n    2\n]\nc: |\n  x\n   y"
    );
    app.shortcut(cx, "z");
    assert_eq!(app.text(cx), initial);
}

#[gpui_kit::test]
fn markdown_continues_tasks_and_exits_empty_markers(cx: &mut TestAppContext) {
    let app = language_doc(cx, "notes.md", "- [x] check");
    app.key(cx, "end");
    app.key(cx, "enter");
    assert_eq!(app.text(cx), "- [x] check\n- [ ] ");
    app.key(cx, "backspace");
    assert_eq!(app.text(cx), "- [x] check\n");
    app.shortcut(cx, "z");
    assert_eq!(app.text(cx), "- [x] check\n- [ ] ");
}

#[gpui_kit::test]
fn markdown_renumbers_siblings_and_skips_fenced_code(cx: &mut TestAppContext) {
    let initial = "1. a\n2. b\n3. c\n\n~~~\n- code\n~~~";
    let app = language_doc(cx, "notes.md", initial);
    app.key(cx, "end");
    app.key(cx, "enter");
    assert_eq!(app.text(cx), "1. a\n2. \n3. b\n4. c\n\n~~~\n- code\n~~~");
    app.shortcut(cx, "z");
    assert_eq!(app.text(cx), initial);
    let at = initial.find("code").unwrap() + 4;
    select(&app, cx, std::slice::from_ref(&(at..at)));
    app.key(cx, "enter");
    assert_eq!(app.text(cx), "1. a\n2. b\n3. c\n\n~~~\n- code\n\n~~~");
}

#[gpui_kit::test]
fn markdown_pastes_link_on_plain_selection(cx: &mut TestAppContext) {
    let app = language_doc(cx, "notes.md", "中文");
    app.shortcut(cx, "a");
    cx.update(|cx| {
        cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(
            "www.example.org".to_owned(),
        ))
    });
    app.shortcut(cx, "v");
    assert_eq!(app.text(cx), "[中文](https://www.example.org)");
    app.shortcut(cx, "z");
    assert_eq!(app.text(cx), "中文");
}
