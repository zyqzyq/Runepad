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
fn large_occurrence_commands_queue_and_discard_stale_results(cx: &mut TestAppContext) {
    let text = format!("one one one\n{}", "other text\n".repeat(6500));
    let app = Fixture::new(cx, &text);
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            for _ in 0..3 {
                s.occurrences(false, w, cx);
            }
        });
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(app.selections(cx), [8..11, 0..3, 4..7]);
    select(&app, cx, std::slice::from_ref(&(0..3)));
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            s.occurrences(true, w, cx);
            s.tabs[0].editor.update(cx, |editor, cx| {
                editor.set_selected_range(5..5, cx);
            });
        });
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(app.selections(cx), vec![5..5]);
}

#[gpui_kit::test]
fn switching_away_and_back_revokes_the_pending_selection_and_its_queue(cx: &mut TestAppContext) {
    let text = format!("word word\n{}", "other text\n".repeat(6500));
    let app = Fixture::new(cx, &text);
    select(&app, cx, std::slice::from_ref(&(0..4)));
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            s.occurrences(false, w, cx);
            s.occurrences(true, w, cx);
            s.new_tab(w, cx);
            s.activate(0, w, cx);
        });
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(app.selections(cx), vec![0..4]);
    app.shortcut(cx, "d");
    assert_eq!(app.selections(cx), [5..9, 0..4]);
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
fn undoing_a_comment_does_not_select_a_line(cx: &mut TestAppContext) {
    let app = language_doc(cx, "test.js", "a中b");
    app.key(cx, "right");
    app.shortcut(cx, "/");
    assert_eq!(app.selections(cx), vec![4..4]);
    app.shortcut(cx, "z");
    assert_eq!(app.text(cx), "a中b");
    assert_eq!(app.selections(cx), vec![1..1]);
}

#[gpui_kit::test]
fn comment_does_not_merge_with_typing(cx: &mut TestAppContext) {
    let app = language_doc(cx, "test.rs", "");
    app.input(cx, "x");
    app.shortcut(cx, "/");
    assert_eq!(app.text(cx), "// x");
    app.shortcut(cx, "z");
    assert_eq!(app.text(cx), "x");
    assert_eq!(app.selections(cx), vec![1..1]);
    app.shortcut(cx, "z");
    assert!(app.text(cx).is_empty());
}

#[gpui_kit::test]
fn comment_keeps_the_caret_and_shared_rows(cx: &mut TestAppContext) {
    let app = language_doc(cx, "test.rs", "  中🙂ab\n xyz");
    select(&app, cx, &[5..5, 2..2, 13..13]);
    app.shortcut(cx, "/");
    assert_eq!(app.text(cx), "  // 中🙂ab\n // xyz");
    assert_eq!(app.selections(cx), vec![8..8, 5..5, 19..19]);
    app.shortcut(cx, "/");
    assert_eq!(app.selections(cx), vec![5..5, 2..2, 13..13]);
    assert_eq!(app.text(cx), "  中🙂ab\n xyz");
}

#[gpui_kit::test]
fn comment_maps_a_reversed_range_ending_at_the_next_line(cx: &mut TestAppContext) {
    let original = " a\n\n   b\nc";
    let app = language_doc(cx, "test.py", original);
    let editor = cx.update(|cx| app.view.read(cx).tabs[0].editor.clone());
    cx.update(|cx| {
        editor.update(cx, |s, cx| {
            s.set_selected_range_with_direction(1..9, true, cx)
        });
    });
    app.shortcut(cx, "/");
    assert_eq!(app.text(cx), " # a\n\n #   b\nc");
    assert_eq!(app.selections(cx), vec![3..13]);
    assert!(cx.update(|cx| editor.read(cx).is_selection_reversed()));
    app.shortcut(cx, "/");
    assert_eq!(app.text(cx), original);
    assert_eq!(app.selections(cx), vec![1..9]);
    assert!(cx.update(|cx| editor.read(cx).is_selection_reversed()));
}

#[gpui_kit::test]
fn block_comment_by_line_leaves_a_caret_inside_the_code(cx: &mut TestAppContext) {
    let app = language_doc(cx, "test.css", "  a {}");
    app.key(cx, "end");
    app.shortcut(cx, "/");
    assert_eq!(app.text(cx), "  /* a {} */");
    assert_eq!(app.selections(cx), vec![9..9]);
    app.shortcut(cx, "/");
    assert_eq!(app.text(cx), "  a {}");
    assert_eq!(app.selections(cx), vec![6..6]);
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
    assert_eq!(app.selections(cx), vec![5..6, 14..17]);
    app.shortcut(cx, "z");
    assert_eq!(app.text(cx), initial);
    select(&app, cx, &[2..3, 8..11]);
    app.key(cx, "alt-shift-a");
    assert_eq!(app.text(cx), "{\n/* a */();\n\n/* bbb */();\n}");
    assert_eq!(app.selections(cx), vec![5..6, 17..20]);
    app.key(cx, "alt-shift-a");
    assert_eq!(app.selections(cx), vec![2..3, 8..11]);
    assert_eq!(app.text(cx), initial);
    app.shortcut(cx, "z");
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
fn shell_and_tsx_keep_comment_shortcuts(cx: &mut TestAppContext) {
    for (file, original, marker) in [
        ("run.sh", "echo hello", "#"),
        ("run.bash", "echo hello", "#"),
        ("run.zsh", "echo hello", "#"),
        ("view.tsx", "const node = <Card />", "//"),
    ] {
        let app = language_doc(cx, file, original);
        app.shortcut(cx, "/");
        assert_eq!(app.text(cx), format!("{marker} {original}"));
        app.shortcut(cx, "/");
        assert_eq!(app.text(cx), original);
    }
    let app = language_doc(cx, "view.tsx", "<Card />");
    app.shortcut(cx, "a");
    app.key(cx, "alt-shift-a");
    assert_eq!(app.text(cx), "/* <Card /> */");
    app.shortcut(cx, "z");
    assert_eq!(app.text(cx), "<Card />");
}

#[gpui_kit::test]
fn js_enter_indents_control_flow_and_unfinished_expressions(cx: &mut TestAppContext) {
    for (path, initial, spaces) in [
        ("logic.js", "if (ok)", 4),
        ("logic.ts", "let data =", 4),
        ("logic.tsx", "    if (ready && valid(data))", 8),
        ("logic.jsx", "const render = () =>", 4),
        ("logic.js", "while (active) run()", 0),
        ("logic.js", "value++", 0),
        ("logic.js", "// if (ok)", 0),
        ("logic.txt", "if (ok)", 0),
    ] {
        let app = language_doc(cx, path, initial);
        app.key(cx, "end");
        app.key(cx, "enter");
        assert_eq!(app.text(cx), format!("{initial}\n{}", " ".repeat(spaces)));
        app.shortcut(cx, "z");
        assert_eq!(app.text(cx), initial);
    }
}

#[gpui_kit::test]
fn jsx_closes_elements_fragments_and_partial_closing_tags_atomically(cx: &mut TestAppContext) {
    for (path, initial, typed, expected) in [
        (
            "view.jsx",
            "const node = <Card",
            ">",
            "const node = <Card>|</Card>",
        ),
        (
            "view.jsx",
            "<Panel><UI.Item id={n}",
            ">",
            "<Panel><UI.Item id={n}>|</UI.Item>",
        ),
        ("view.js", "const node = <", ">", "const node = <>|</>"),
        ("view.jsx", "<Card>中文<", "/", "<Card>中文</Card>|"),
        ("view.jsx", "<><", "/", "<></>|"),
        ("view.tsx", "<Card", ">", "<Card>|"),
        ("view.tsx", "<><", "/", "<></|"),
        ("view.jsx", "<img /", ">", "<img />|"),
        (
            "view.jsx",
            "const name = '<Card",
            ">",
            "const name = '<Card>|",
        ),
        ("view.jsx", "// <Card", ">", "// <Card>|"),
        ("view.jsx", "x < value ", ">", "x < value >|"),
        (
            "view.ts",
            "type T = Array<Item",
            ">",
            "type T = Array<Item>|",
        ),
    ] {
        let app = language_doc(cx, path, initial);
        app.key(cx, "end");
        app.input(cx, typed);
        assert_eq!(app.text(cx), expected.replace('|', ""), "{initial}");
        let caret = expected.find('|').unwrap();
        assert_eq!(app.selections(cx), vec![caret..caret]);
        app.shortcut(cx, "z");
        assert_eq!(app.text(cx), initial);
        app.shortcut(cx, "shift-z");
        assert_eq!(app.text(cx), expected.replace('|', ""));
    }
}

#[gpui_kit::test]
fn jsx_leaves_existing_closers_paste_and_search_input_alone(cx: &mut TestAppContext) {
    let app = language_doc(cx, "view.jsx", "<Card</Card>");
    select(&app, cx, std::slice::from_ref(&(5..5)));
    app.input(cx, ">");
    assert_eq!(app.text(cx), "<Card></Card>");
    app.shortcut(cx, "a");
    cx.update(|cx| cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string("<Link>".into())));
    app.shortcut(cx, "v");
    assert_eq!(app.text(cx), "<Link>");
    app.key(cx, "backspace");
    app.shortcut(cx, "f");
    app.input(cx, ">");
    assert_eq!(app.text(cx), "<Link");
}

#[gpui_kit::test]
fn jsx_completion_is_separate_from_typing_and_comment_shortcuts(cx: &mut TestAppContext) {
    let app = language_doc(cx, "view.jsx", "<Card");
    app.key(cx, "end");
    app.input(cx, "X");
    app.input(cx, ">");
    app.input(cx, "z");
    assert_eq!(app.text(cx), "<CardX>z</CardX>");
    app.shortcut(cx, "z");
    assert_eq!(app.text(cx), "<CardX></CardX>");
    app.shortcut(cx, "z");
    assert_eq!(app.text(cx), "<CardX");
    app.shortcut(cx, "z");
    assert_eq!(app.text(cx), "<Card");

    let app = language_doc(cx, "view.jsx", "<Card><");
    app.key(cx, "end");
    app.shortcut(cx, "/");
    assert_eq!(app.text(cx), "// <Card><");
    app.shortcut(cx, "z");
    assert_eq!(app.text(cx), "<Card><");
}

#[gpui_kit::test]
fn jsx_does_not_complete_an_ime_preedit(cx: &mut TestAppContext) {
    use gpui_kit::{InputEvent, KeyDownEvent, Keystroke};
    let app = language_doc(cx, "view.jsx", "<Card");
    app.key(cx, "end");
    cx.update_window(app.window.into(), |_, w, cx| {
        let editor = app.view.read(cx).tabs[0].editor.clone();
        editor.update(cx, |state, cx| {
            state.replace_and_mark_text_in_range(None, "Name", Some(4..4), w, cx);
        });
        let event = KeyDownEvent {
            keystroke: Keystroke {
                key: ">".into(),
                key_char: Some(">".into()),
                ..Default::default()
            },
            is_held: false,
            prefer_character_input: false,
        };
        w.dispatch_event(event.to_platform_input(), cx);
        assert!(editor.read(cx).is_composing());
        editor.update(cx, |state, cx| {
            state.replace_text_in_range(None, "中", w, cx)
        });
    })
    .unwrap();
    assert_eq!(app.text(cx), "<Card中");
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
    assert_eq!(app.text(cx), "- [x] check\n      ");
    app.key(cx, "backspace");
    assert_eq!(app.text(cx), "- [x] check\n");
    app.shortcut(cx, "z");
    assert_eq!(app.text(cx), "- [x] check\n      ");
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

// Expected edits from the locked @codemirror/lang-markdown 6.5.0 used by
// both Tauri baselines. All strings are synthetic. "|" marks the caret.
#[gpui_kit::test]
fn markdown_lists_and_quotes(cx: &mut TestAppContext) {
    let app = language_doc(cx, "notes.md", "hello");
    for (input, expected) in [
        ("- a\n  - b\n  - |", "- a\n  - b\n \n  - |"),
        ("- a\n  - |", "- a\n- |"),
        ("1. a\n   1. |", "1. a\n2. |"),
        ("- hi\n  - foo\n    - |", "- hi\n  - foo\n  - |"),
        ("- a\n  continued|", "- a\n  continued\n  |"),
        ("- a\ncontinued|", "- a\ncontinued\n|"),
        ("- a\nab- |", "- a\nab-\n|"),
        ("> - parent\n> ab- |", "> - parent\n> ab-\n|"),
        ("- a\n  5. |", "- a\n  5.\n  |"),
        ("1. a\n   + |", "1. a\n   +\n   |"),
        ("- parent\n    - |", "- parent\n- |"),
        ("- parent\n\t- child|", "- parent\n\t- child\n    - |"),
        ("1. parent\n\t1. child|", "1. parent\n\t1. child\n    2. |"),
        ("> - a\n> \t- nested|", "> - a\n> \t- nested\n>   - |"),
        ("- a\n\t- |", "- a\n- |"),
        ("- a\n\t abc|", "- a\n\t abc\n  |"),
        ("- a\n\t- x\n\t  abc|", "- a\n\t- x\n\t  abc\n      |"),
        ("- a\n\t- x\n\t- |", "- a\n\t- x\n \n\t- |"),
        ("1. a\n\t1. |", "1. a\n2. |"),
        ("- a\n\t- nested\n\t\t- |", "- a\n\t- nested\n\t- |"),
        ("> - a\n> \t- |", "> - a\n> - |"),
        ("- [x] parent\n  - |", "- [x] parent\n- [ ] |"),
        ("1. a\n   1.|", "1. a\n2. |"),
        ("- a\n  -|", "- a\n  -\n  |"),
        (
            "1. a\n   > 1. child|\n   > 2. child\n2. b",
            "1. a\n   > 1. child\n   > 2. |\n   > 3. child\n2. b",
        ),
        (
            "- a\n  - abc\n    body\n    more|",
            "- a\n  - abc\n    body\n    more\n    |",
        ),
        ("- a\n- |", "- a\n\n- |"),
        ("- a\n\n- |", "- a\n\n|"),
        ("- a\n\n- two|", "- a\n\n- two\n\n- |"),
        ("- a\n- b\n- |", "- a\n- b\n|"),
        ("> - a\n>\n> - b|", "> - a\n>\n> - b\n>\n> - |"),
        ("> > a\n> > b|", "> > a\n> > b\n> > |"),
        ("> > \n> > |", "> \n> |"),
        ("> - a\n> - |", "> - a\n>\n> - |"),
        ("- > hi|", "- > hi\n  > |"),
        (
            "1. A\n   1. child\n   2. child\n   3. |\n2. B",
            "1. A\n   1. child\n   2. child\n2. |\n3. B",
        ),
        ("1. abc\n2. def\n3. |\n4. xxx", "1. abc\n2. def\n|\n3. xxx"),
        ("-   [X]   hi|", "-   [X]   hi\n-   [ ]   |"),
    ] {
        let pos = input.find('|').unwrap();
        let caret = expected.find('|').unwrap();
        let initial = input.replace('|', "");
        app.shortcut(cx, "a");
        cx.update(|cx| cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(initial.clone())));
        app.shortcut(cx, "v");
        select(&app, cx, std::slice::from_ref(&(pos..pos)));
        app.key(cx, "enter");
        assert_eq!(app.text(cx), expected.replace('|', ""), "{input:?}");
        assert_eq!(app.selections(cx), vec![caret..caret], "{input:?}");
        app.shortcut(cx, "z");
        assert_eq!(app.text(cx), initial, "undo {input:?}");
    }
}

#[gpui_kit::test]
fn markdown_backspace_one_level(cx: &mut TestAppContext) {
    let app = language_doc(cx, "notes.md", "hello");
    for (input, expected) in [
        ("-   |text", "- |text"),
        ("> - |text", "> |text"),
        ("> > |", "> |"),
        ("- a\n  + |", "- a\n  |"),
        ("- a\n  - b\n  - |", "- a\n  - b\n    |"),
        ("- a\n  |", "- a\n|"),
        ("- a\n  |continuation", "- a\n|continuation"),
        ("> - a\n> - |", "> - a\n>   |"),
        ("  - a\n  - |", "  - a\n    |"),
    ] {
        let pos = input.find('|').unwrap();
        let caret = expected.find('|').unwrap();
        let initial = input.replace('|', "");
        app.shortcut(cx, "a");
        cx.update(|cx| cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(initial.clone())));
        app.shortcut(cx, "v");
        select(&app, cx, std::slice::from_ref(&(pos..pos)));
        app.key(cx, "backspace");
        assert_eq!(app.text(cx), expected.replace('|', ""), "{input:?}");
        assert_eq!(app.selections(cx), vec![caret..caret], "{input:?}");
        app.shortcut(cx, "z");
        assert_eq!(app.text(cx), initial, "undo {input:?}");
    }
}

#[gpui_kit::test]
fn markdown_link_paste_only_on_plain_parts_of_inline_text(cx: &mut TestAppContext) {
    let app = language_doc(cx, "notes.md", "hello");
    for (input, wrap) in [
        ("**bold** |中文| [site](other)", true),
        ("[site](other) |中文|", true),
        ("- |plain|", true),
        ("*a |word| b*", true),
        ("|one\ntwo|", true),
        ("[|text|](url)", false),
        ("|*intro* and text|", false),
        ("> |one\n> two|", false),
        ("~~~\n|text|\n~~~", false),
        ("**|word|**", false),
    ] {
        let initial = input.replace('|', "");
        let from = input.find('|').unwrap();
        let to = input.rfind('|').unwrap() - 1;
        app.shortcut(cx, "a");
        cx.update(|cx| cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(initial.clone())));
        app.shortcut(cx, "v");
        select(&app, cx, std::slice::from_ref(&(from..to)));
        let url = "https://example.org";
        cx.update(|cx| cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(url.into())));
        app.shortcut(cx, "v");
        let inserted = if wrap {
            format!("[{}]({url})", &initial[from..to])
        } else {
            url.to_owned()
        };
        assert_eq!(
            app.text(cx),
            format!("{}{}{}", &initial[..from], inserted, &initial[to..]),
            "{input:?}"
        );
        app.shortcut(cx, "z");
        assert_eq!(app.text(cx), initial);
    }
}
