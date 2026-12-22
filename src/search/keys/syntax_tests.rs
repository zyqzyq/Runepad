//! In-memory checks for CodeMirror syntax, folding and indentation commands.
use super::*;
use std::ops::Range;

fn fixture(cx: &mut TestAppContext, name: &str, source: &str) -> Fixture {
    Fixture::with_tab(
        cx,
        Document {
            path: Some(name.into()),
            ..Default::default()
        },
        Some(source.to_owned()),
    )
}

fn select(app: &Fixture, cx: &mut TestAppContext, ranges: impl IntoIterator<Item = Range<usize>>) {
    cx.update(|cx| {
        let view = app.view.read(cx);
        let editor = view.tabs[view.layout.active].editor.clone();
        editor.update(cx, |s, cx| {
            s.set_selections(ranges.into_iter().map(|r| (r, false)).collect(), cx);
        });
    });
    app.render(cx);
}

fn caret(app: &Fixture, cx: &mut TestAppContext, offset: usize) {
    select(app, cx, std::iter::once(offset..offset));
}

const LEFT: &str = if cfg!(target_os = "macos") {
    "ctrl-left"
} else {
    "alt-left"
};
const RIGHT: &str = if cfg!(target_os = "macos") {
    "ctrl-right"
} else {
    "alt-right"
};

#[gpui_kit::test]
fn json_strings_separators_and_adjacent_tokens(cx: &mut TestAppContext) {
    let app = fixture(cx, "a.json", "{\n\"foo\": [1, 2]\n}");
    app.shortcut(cx, "i");
    assert_eq!(app.selections(cx), vec![0..1]);
    app.shortcut(cx, "i");
    assert_eq!(app.selections(cx), vec![0..17]);
    caret(&app, cx, 3);
    app.shortcut(cx, "i");
    assert_eq!(app.selections(cx), vec![2..7]);
    app.shortcut(cx, "i");
    assert_eq!(app.selections(cx), vec![2..15]);
    caret(&app, cx, 7);
    app.key(cx, RIGHT);
    assert_eq!(app.selections(cx), vec![15..15]);
    caret(&app, cx, 11);
    app.key(cx, RIGHT);
    assert_eq!(app.selections(cx), vec![14..14]);
    caret(&app, cx, 13);
    app.key(cx, LEFT);
    assert_eq!(app.selections(cx), vec![10..10]);
}

#[gpui_kit::test]
fn bracket_priority_and_index_expressions(cx: &mut TestAppContext) {
    let app = fixture(cx, "a.js", "a(b)[3]");
    caret(&app, cx, 4);
    app.shortcut(cx, "shift-\\");
    assert_eq!(app.selections(cx), vec![1..1]);
    app.key(cx, RIGHT);
    assert_eq!(app.selections(cx), vec![4..4]);
    app.key(cx, RIGHT);
    assert_eq!(app.selections(cx), vec![7..7]);
    app.key(cx, LEFT);
    assert_eq!(app.selections(cx), vec![4..4]);
    let plain = Fixture::new(cx, "中(b)[3]");
    caret(&plain, cx, 6);
    plain.shortcut(cx, "shift-\\");
    assert_eq!(plain.selections(cx), vec![3..3]);
}

#[gpui_kit::test]
fn bracket_fallback_keeps_string_and_code_separate(cx: &mut TestAppContext) {
    let app = fixture(cx, "a.js", "foo(\")\")");
    caret(&app, cx, 5);
    app.shortcut(cx, "shift-\\");
    assert_eq!(app.selections(cx), vec![5..5]);
    caret(&app, cx, 3);
    app.shortcut(cx, "shift-\\");
    assert_eq!(app.selections(cx), vec![8..8]);
    let plain = Fixture::new(cx, "(汉[字])");
    plain.shortcut(cx, "shift-\\");
    assert_eq!(plain.selections(cx), vec![10..10]);
    plain.shortcut(cx, "shift-\\");
    assert_eq!(plain.selections(cx), vec![0..0]);
}

fn folded(app: &Fixture, cx: &mut TestAppContext) -> Vec<usize> {
    cx.update(|cx| {
        let view = app.view.read(cx);
        view.tabs[view.layout.active]
            .editor
            .read(cx)
            .display_map()
            .folded_ranges()
            .iter()
            .map(|r| r.start_line)
            .collect()
    })
}

#[gpui_kit::test]
fn folded_line_marker_expands_only_its_own_range_without_editing(cx: &mut TestAppContext) {
    let source = "const a = {\n  x: 1\n};\nconst b = {\n  y: 2\n};";
    let app = fixture(cx, "a.js", source);
    app.key(cx, "ctrl-alt-[");
    assert_eq!(folded(&app, cx), vec![0, 3]);
    cx.update_window(app.window.into(), |_, w, cx| {
        w.click(("fold-marker", 3usize), cx);
    })
    .unwrap();
    app.render(cx);
    assert_eq!(folded(&app, cx), vec![0]);
    assert_eq!(app.text(cx), source);
    cx.update(|cx| assert_eq!(app.view.read(cx).tabs[0].revision, 0));
}

#[gpui_kit::test]
fn fold_outermost_and_keep_manual_nested_folds(cx: &mut TestAppContext) {
    let app = fixture(cx, "a.js", "{\n{\na()\n}\n}\n{\nb()\n}");
    let fold = if cfg!(target_os = "macos") {
        "alt-["
    } else {
        "shift-["
    };
    let unfold = if cfg!(target_os = "macos") {
        "alt-]"
    } else {
        "shift-]"
    };
    app.key(cx, "ctrl-alt-[");
    assert_eq!(folded(&app, cx), vec![0, 5]);
    select(&app, cx, [0..0, 12..12]);
    app.shortcut(cx, unfold);
    assert!(folded(&app, cx).is_empty());
    app.shortcut(cx, fold);
    assert_eq!(folded(&app, cx), vec![0]);
    app.key(cx, "ctrl-alt-]");
    caret(&app, cx, 2);
    app.shortcut(cx, fold);
    assert_eq!(folded(&app, cx), vec![1]);
    app.key(cx, "ctrl-alt-[");
    caret(&app, cx, 0);
    app.shortcut(cx, unfold);
    assert_eq!(folded(&app, cx), vec![1, 5]);
}

#[gpui_kit::test]
fn js_hanging_arguments_switch_and_control_flow(cx: &mut TestAppContext) {
    for (before, after) in [
        (
            "if (foo) {\nlet x = foo(  a,\nb,\n c\n);\n}",
            "if (foo) {\n    let x = foo(  a,\n                  b,\n                  c\n               );\n}",
        ),
        (
            "switch (n) {\ncase 1:\nfoo()\nbreak;\ndefault:\nbar()\n}",
            "switch (n) {\n    case 1:\n        foo()\n        break;\n    default:\n        bar()\n}",
        ),
        ("if (x)\nf()\nelse\ng()", "if (x)\n    f()\nelse\n    g()"),
        (
            "const a =\n  foo(\n abc,\nb\n);",
            "const a =\n    foo(\n        abc,\n        b\n    );",
        ),
    ] {
        let app = fixture(cx, "a.js", before);
        app.shortcut(cx, "a");
        app.shortcut(cx, "alt-\\");
        assert_eq!(app.text(cx), after);
        app.shortcut(cx, "z");
        assert_eq!(app.text(cx), before);
    }
}

#[gpui_kit::test]
fn partial_json_selection_uses_existing_parent_indent(cx: &mut TestAppContext) {
    let app = fixture(cx, "a.json", "{\n  \"foo\": [\n1,\n2\n]\n}");
    caret(&app, cx, 13);
    app.shortcut(cx, "alt-\\");
    assert_eq!(app.text(cx), "{\n  \"foo\": [\n      1,\n2\n]\n}");
}

#[gpui_kit::test]
fn empty_braced_blocks_do_not_reject_a_safe_reindent(cx: &mut TestAppContext) {
    let app = fixture(cx, "a.rs", "fn empty() {}\nfn f() {\nlet x = 1;\n}");
    app.shortcut(cx, "a");
    app.shortcut(cx, "alt-\\");
    assert_eq!(app.text(cx), "fn empty() {}\nfn f() {\n    let x = 1;\n}");
}

#[gpui_kit::test]
fn python_hanging_arguments_use_updated_parent_indent(cx: &mut TestAppContext) {
    let app = fixture(cx, "a.py", "def f():\n  x=f(  a,\n    b\n      )");
    app.shortcut(cx, "a");
    app.shortcut(cx, "alt-\\");
    assert_eq!(
        app.text(cx),
        "def f():\n    x=f(  a,\n          b\n       )"
    );
}

#[gpui_kit::test]
fn markdown_inline_parent_selection(cx: &mut TestAppContext) {
    let app = fixture(cx, "a.md", "Hi **bold** and [title](url), `code`");
    for (at, expected) in [
        (3, 3..5),
        (6, 3..11),
        (18, 16..28),
        (25, 24..27),
        (32, 30..36),
    ] {
        caret(&app, cx, at);
        app.shortcut(cx, "i");
        assert_eq!(app.selections(cx), vec![expected]);
    }
    app.shortcut(cx, "i");
    assert_eq!(app.selections(cx), vec![0..36]);
    for (at, next, previous) in [(6, 11, 3), (18, 23, 16), (25, 27, 24), (32, 36, 30)] {
        caret(&app, cx, at);
        app.key(cx, RIGHT);
        assert_eq!(app.selections(cx), vec![next..next]);
        caret(&app, cx, at);
        app.key(cx, LEFT);
        assert_eq!(app.selections(cx), vec![previous..previous]);
    }
}

#[gpui_kit::test]
fn markdown_inline_resolves_byte_offsets_across_paragraphs(cx: &mut TestAppContext) {
    let app = fixture(cx, "a.md", "one **abc**\n\n汉字 **abc**");
    select(&app, cx, [7..7, 23..23]);
    app.shortcut(cx, "i");
    assert_eq!(app.selections(cx), vec![4..11, 20..27]);
}

#[gpui_kit::test]
fn markdown_inline_navigation_beyond_64_kib_in_one_paragraph(cx: &mut TestAppContext) {
    let prefix = format!("{}\n", "text ".repeat(20)).repeat(680);
    let start = prefix.len();
    let app = fixture(cx, "a.md", &format!("{prefix}**word**"));
    caret(&app, cx, start + 4);
    app.shortcut(cx, "i");
    assert_eq!(app.selections(cx), vec![start..start + 8]);
}
