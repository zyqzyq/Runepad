use super::*;
use gpui_kit::px;
use std::{ops::Range, time::Duration};

fn preview(app: &Fixture, cx: &mut TestAppContext) -> Vec<Range<usize>> {
    cx.executor().advance_clock(Duration::from_millis(100));
    cx.run_until_parked();
    cx.update(|cx| {
        let s = app.view.read(cx);
        s.tabs[s.layout.active]
            .search
            .as_ref()
            .unwrap()
            .preview_ranges(cx)
    })
}

#[gpui_kit::test]
fn find_and_replace_share_the_pattern_but_toggle_independently(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, "a1 a2");
    app.shortcut(cx, "f");
    cx.update_window(app.window.into(), |_, w, cx| {
        assert!(w.try_find("rx-replacement").is_none());
        w.click("rx-regex", cx);
        w.click("rx-query", cx);
    })
    .unwrap();
    app.input(cx, r"a(\d)");
    app.key(cx, "enter");
    cx.run_until_parked();
    assert_eq!(app.selections(cx), vec![0..2]);

    app.shortcut(cx, "r");
    app.input(cx, "$1");
    app.shortcut(cx, "f");
    cx.update_window(app.window.into(), |_, w, cx| {
        assert_eq!(w.find("rx-query").value(), Some(r"a(\d)"));
        assert_eq!(w.find("rx-query").focused(), Some(true));
        assert!(w.try_find("rx-replacement").is_none());
        w.click("rx-disclosure", cx);
        assert_eq!(w.find("rx-replacement").value(), Some("$1"));
        assert_eq!(w.find("rx-replacement").focused(), Some(true));
    })
    .unwrap();
    app.shortcut(cx, "r");
    cx.update_window(app.window.into(), |_, w, _| {
        assert!(w.try_find("rx-query").is_none());
    })
    .unwrap();
    assert_eq!(app.text(cx), "a1 a2");
    assert_eq!(app.selections(cx), vec![0..2]);
}

#[gpui_kit::test]
fn empty_search_retains_replacement_and_tab_expands_it(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, "original");
    app.shortcut(cx, "f");
    app.key(cx, "tab");
    app.input(cx, "new");
    app.key(cx, "enter");
    cx.update_window(app.window.into(), |_, w, cx| {
        assert_eq!(w.find("rx-query").focused(), Some(true));
        assert_eq!(w.find("rx-replacement").value(), Some("new"));
        w.click("rx-disclosure", cx);
        assert!(w.try_find("rx-replacement").is_none());
    })
    .unwrap();
    app.key(cx, "shift-tab");
    cx.update_window(app.window.into(), |_, w, _| {
        assert_eq!(w.find("rx-replacement").focused(), Some(true));
    })
    .unwrap();
    app.key(cx, "escape");
    app.input(cx, "!");
    assert_eq!(app.text(cx), "!original");
}

#[gpui_kit::test]
fn keyboard_finds_whole_js_identifiers_and_replaces_them_once(cx: &mut TestAppContext) {
    let original = "const $foo = foo";
    let app = Fixture::with_tab(
        cx,
        Document {
            path: Some("example.js".into()),
            ..Default::default()
        },
        Some(original.into()),
    );
    let focused = |cx: &mut TestAppContext, id: &'static str| {
        cx.update_window(app.window.into(), |_, w, _| {
            assert_eq!(w.find(id).focused(), Some(true), "{id}");
        })
        .unwrap();
    };
    app.shortcut(cx, "f");
    app.input(cx, "foo");
    app.key(cx, "tab");
    app.input(cx, "bar");
    assert_eq!(preview(&app, cx), vec![7..10, 13..16]);
    app.key(cx, "tab");
    focused(cx, "rx-case");
    app.key(cx, "shift-tab");
    focused(cx, "rx-replacement");
    app.key(cx, "tab");
    app.key(cx, "tab");
    focused(cx, "rx-word");
    // GPUI buttons activate on key-up. Fixture::key only sends a key-down.
    cx.update_window(app.window.into(), |_, w, cx| w.press("space", cx))
        .unwrap();
    assert_eq!(preview(&app, cx), vec![13..16]);
    app.key(cx, "tab");
    focused(cx, "rx-regex");
    cx.update_window(app.window.into(), |_, w, cx| w.press("enter", cx))
        .unwrap();
    assert_eq!(preview(&app, cx), vec![13..16]);
    for id in [
        "rx-scope",
        "rx-select",
        "rx-prev",
        "rx-next",
        "rx-replace",
        "rx-all",
    ] {
        app.key(cx, "tab");
        focused(cx, id);
    }
    cx.update_window(app.window.into(), |_, w, cx| w.press("enter", cx))
        .unwrap();
    cx.run_until_parked();
    assert_eq!(app.text(cx), "const $foo = bar");
    app.key(cx, "escape");
    app.shortcut(cx, "z");
    assert_eq!(app.text(cx), original);
}

fn select_body(app: &Fixture, cx: &mut TestAppContext, span: Range<usize>) {
    cx.update(|cx| {
        let s = app.view.read(cx);
        let editor = s.tabs[s.layout.active].editor.clone();
        editor.update(cx, |e, cx| e.set_selected_range(span, cx));
    });
}

fn click(app: &Fixture, cx: &mut TestAppContext, id: &'static str) {
    cx.update_window(app.window.into(), |_, w, cx| w.click(id, cx))
        .unwrap();
    cx.run_until_parked();
    app.render(cx);
}

#[gpui_kit::test]
fn real_multiline_search_grows_preserves_paths_and_replaces_only_in_scope(cx: &mut TestAppContext) {
    let block = "目录\tC:\\new\n下一行";
    let body = format!("{block}\n{block}");
    let app = Fixture::new(cx, &body);
    select_body(&app, cx, 0..block.len());
    app.shortcut(cx, "f");
    click(&app, cx, "rx-scope");
    assert_eq!(preview(&app, cx), vec![0..block.len()]);
    app.shortcut(cx, "r");
    app.input(cx, "root");
    app.shortcut(cx, "shift-space");
    app.input(cx, r"C:\temp");
    app.shortcut(cx, "enter");
    app.input(cx, "完成");
    cx.update_window(app.window.into(), |_, w, _| {
        let find = w.find("rx-query");
        let replacement = w.find("rx-replacement");
        assert_eq!(find.value(), Some(block));
        assert_eq!(replacement.value(), Some("root\tC:\\temp\n完成"));
        assert!(find.bounds().size.height > px(34.));
        assert!(replacement.bounds().size.height > px(34.));
    })
    .unwrap();
    click(&app, cx, "rx-all");
    assert_eq!(app.text(cx), format!("root\tC:\\temp\n完成\n{block}"));
    app.key(cx, "escape");
    app.shortcut(cx, "z");
    assert_eq!(app.text(cx), body);
}

#[gpui_kit::test]
fn history_recalls_complete_submissions_across_tabs_and_forgets_individual_items(
    cx: &mut TestAppContext,
) {
    let app = Fixture::new(cx, "a\nb");
    app.shortcut(cx, "f");
    app.input(cx, "missing");
    app.key(cx, "enter");
    cx.run_until_parked();
    app.shortcut(cx, "a");
    app.input(cx, "a\nb");
    app.key(cx, "tab");
    app.input(cx, "A\nB");
    click(&app, cx, "rx-all");
    assert_eq!(app.text(cx), "A\nB");
    app.shortcut(cx, "n");
    app.shortcut(cx, "f");
    app.input(cx, "not submitted");
    app.key(cx, "alt-down");
    app.key(cx, "down");
    app.key(cx, "enter");
    cx.run_until_parked();
    app.render(cx);
    cx.update_window(app.window.into(), |_, w, _| {
        assert_eq!(w.find("rx-query").value(), Some("missing"));
        assert!(w.try_find("rx-history-clear").is_none());
    })
    .unwrap();
    click(&app, cx, "rx-query-history");
    app.key(cx, "down");
    app.key(cx, "delete");
    app.key(cx, "enter");
    app.key(cx, "tab");
    click(&app, cx, "rx-replacement-history");
    app.key(cx, "enter");
    app.render(cx);
    cx.update_window(app.window.into(), |_, w, _| {
        assert_eq!(w.find("rx-query").value(), Some("a\nb"));
        assert_eq!(w.find("rx-replacement").value(), Some("A\nB"));
    })
    .unwrap();
    click(&app, cx, "rx-query-history");
    click(&app, cx, "rx-history-clear");
    click(&app, cx, "rx-query-history");
    cx.update_window(app.window.into(), |_, w, _| {
        assert!(w.try_find("rx-history-clear").is_none());
        assert_eq!(w.find("rx-query").value(), Some("a\nb"));
    })
    .unwrap();
    app.key(cx, "escape");
    app.render(cx);
    cx.update_window(app.window.into(), |_, w, _| {
        assert!(w.try_find("rx-query").is_some());
    })
    .unwrap();
    assert_eq!(app.text(cx), "");
}

#[gpui_kit::test]
fn scoped_seed_preserves_tabs_and_literal_backslashes(cx: &mut TestAppContext) {
    for shortcut in ["f", "alt-f"] {
        let app = Fixture::new(cx, "a\tb\\t a\tb\\t");
        select_body(&app, cx, 0..5);
        app.shortcut(cx, shortcut);
        app.key(cx, "tab");
        app.input(cx, "X");
        click(&app, cx, "rx-scope");
        assert_eq!(preview(&app, cx), vec![0..5]);
        click(&app, cx, "rx-all");
        assert_eq!(app.text(cx), "X a\tb\\t");
    }
}

#[gpui_kit::test]
fn scoped_regex_keeps_original_bounds_during_navigation_and_growing_replacements(
    cx: &mut TestAppContext,
) {
    let original = "a0\na1\na2\na3";
    let app = Fixture::new(cx, original);
    select_body(&app, cx, 3..8);
    app.shortcut(cx, "alt-f");
    app.input(cx, r"a(\d)");
    app.key(cx, "tab");
    app.input(cx, "值$1");
    click(&app, cx, "rx-scope");
    assert_eq!(preview(&app, cx), vec![3..5, 6..8]);
    click(&app, cx, "rx-next");
    assert_eq!(app.selections(cx), vec![3..5]);
    click(&app, cx, "rx-prev");
    assert_eq!(app.selections(cx), vec![6..8]);
    click(&app, cx, "rx-next");
    click(&app, cx, "rx-replace");
    assert_eq!(app.text(cx), "a0\n值1\na2\na3");
    assert_eq!(preview(&app, cx), vec![8..10]);
    click(&app, cx, "rx-all");
    assert_eq!(app.text(cx), "a0\n值1\n值2\na3");
    assert!(preview(&app, cx).is_empty());

    app.key(cx, "escape");
    app.shortcut(cx, "n");
    app.input(cx, "other");
    app.key(cx, "ctrl-tab");
    app.shortcut(cx, "z");
    assert_eq!(app.text(cx), "a0\n值1\na2\na3");
    app.shortcut(cx, "z");
    assert_eq!(app.text(cx), original);
    app.key(cx, "ctrl-tab");
    assert_eq!(app.text(cx), "other");
}

#[gpui_kit::test]
fn scoped_find_all_resets_when_closed_and_cancels_outstanding_whole_file_changes(
    cx: &mut TestAppContext,
) {
    let app = Fixture::new(cx, "a a a a");
    select_body(&app, cx, 2..5);
    app.shortcut(cx, "f");
    app.input(cx, "a");
    app.key(cx, "tab");
    app.input(cx, "x");
    cx.update_window(app.window.into(), |_, w, cx| {
        w.click("rx-all", cx);
        w.click("rx-scope", cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(app.text(cx), "a a a a");
    assert_eq!(preview(&app, cx), vec![2..3, 4..5]);
    click(&app, cx, "rx-select");
    let mut ranges = app.selections(cx);
    ranges.sort_by_key(|r| r.start);
    assert_eq!(ranges, vec![2..3, 4..5]);
    app.key(cx, "escape");
    select_body(&app, cx, 0..0);
    app.shortcut(cx, "f");
    assert_eq!(preview(&app, cx), vec![0..1, 2..3, 4..5, 6..7]);
}

#[gpui_kit::test]
fn empty_or_stale_scope_never_falls_back_to_full_document_replace(cx: &mut TestAppContext) {
    for remove_by_search in [true, false] {
        let app = Fixture::new(cx, "a a a");
        select_body(&app, cx, 2..3);
        app.shortcut(cx, "r");
        click(&app, cx, "rx-scope");
        if remove_by_search {
            click(&app, cx, "rx-all");
        } else {
            cx.update_window(app.window.into(), |_, w, cx| {
                let editor = app.view.read(cx).tabs[0].editor.clone();
                editor.update(cx, |e, cx| e.replace("", w, cx));
            })
            .unwrap();
            app.render(cx);
        }
        assert_eq!(app.text(cx), "a  a");
        assert!(preview(&app, cx).is_empty());
        click(&app, cx, "rx-all");
        assert_eq!(app.text(cx), "a  a");
        click(&app, cx, "rx-scope");
        assert_eq!(preview(&app, cx), vec![0..1, 3..4]);
    }
}

#[gpui_kit::test]
fn whole_word_checkbox_filters_jsx_preview_and_replace_all(cx: &mut TestAppContext) {
    let app = Fixture::with_tab(
        cx,
        Document {
            path: Some("example.jsx".into()),
            ..Default::default()
        },
        Some("const $foo = foo".into()),
    );
    app.shortcut(cx, "r");
    cx.update_window(app.window.into(), |_, w, cx| {
        w.input("bar", cx);
        w.click("rx-word", cx);
        w.click("rx-query", cx);
        w.input("foo", cx);
    })
    .unwrap();
    assert_eq!(preview(&app, cx), vec![13..16]);
    cx.update_window(app.window.into(), |_, w, cx| w.click("rx-all", cx))
        .unwrap();
    cx.run_until_parked();
    assert_eq!(app.text(cx), "const $foo = bar");
}

#[gpui_kit::test]
fn changing_the_filename_invalidates_whole_word_jobs(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, "$foo foo");
    app.shortcut(cx, "f");
    app.input(cx, "foo");
    app.key(cx, "tab");
    app.input(cx, "bar");
    cx.update_window(app.window.into(), |_, w, cx| w.click("rx-word", cx))
        .unwrap();
    assert_eq!(preview(&app, cx), vec![1..4, 5..8]);
    cx.update_window(app.window.into(), |_, w, cx| {
        w.click("rx-all", cx);
        app.view.update(cx, |s, cx| {
            s.tabs[0].doc.path = Some("script.ts".into());
            s.refresh_preview(cx);
        });
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(app.text(cx), "$foo foo");
    assert_eq!(preview(&app, cx), vec![5..8]);
}

#[gpui_kit::test]
fn dollar_is_part_of_javascript_identifiers_only(cx: &mut TestAppContext) {
    let app = Fixture::with_tab(
        cx,
        Document {
            path: Some("view.tsx".into()),
            ..Default::default()
        },
        Some("$foo $foo2 foo $foo".into()),
    );
    app.key(cx, "right");
    app.shortcut(cx, "d");
    assert_eq!(app.selections(cx), vec![0..4]);
    app.shortcut(cx, "d");
    assert_eq!(app.selections(cx), vec![15..19, 0..4]);
    app.shortcut(cx, "n");
    app.input(cx, "$foo");
    app.shortcut(cx, "d");
    assert_eq!(app.selections(cx), vec![1..4]);
}

#[gpui_kit::test]
fn undo_selection_retains_two_hundred_changes_in_one_revision(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, &"a".repeat(205));
    let editor = cx.update(|cx| app.view.read(cx).tabs[0].editor.clone());
    for i in 1..=205 {
        cx.update(|cx| editor.update(cx, |s, cx| s.set_selected_range(i..i, cx)));
    }
    for _ in 0..200 {
        app.shortcut(cx, "u");
    }
    assert_eq!(app.selections(cx), vec![5..5]);
    app.shortcut(cx, "u");
    assert_eq!(app.selections(cx), vec![5..5]);
    app.key(
        cx,
        if cfg!(target_os = "macos") {
            "cmd-shift-u"
        } else {
            "alt-u"
        },
    );
    assert_eq!(app.selections(cx), vec![6..6]);
}

#[gpui_kit::test]
fn escape_collapses_an_ordinary_selection_at_its_active_end(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, "a中🙂");
    app.shortcut(cx, "a");
    app.key(cx, "escape");
    assert_eq!(app.selections(cx), vec![8..8]);
    app.key(cx, "shift-left");
    app.key(cx, "shift-left");
    assert_eq!(app.selections(cx), vec![1..8]);
    app.key(cx, "escape");
    assert_eq!(app.selections(cx), vec![1..1]);
    app.input(cx, "!");
    assert_eq!(app.text(cx), "a!中🙂");
}

#[gpui_kit::test]
fn preview_spans_long_regex_without_clipping_or_false_end(cx: &mut TestAppContext) {
    let doc = format!("前{}\n尾", "中".repeat(50_000));
    let app = Fixture::new(cx, &doc);
    app.shortcut(cx, "alt-f");
    app.input(cx, r"前中+\n尾");
    assert_eq!(preview(&app, cx), vec![0..doc.len()]);
    app.key(cx, "enter");
    cx.run_until_parked();
    assert_eq!(app.selections(cx), vec![0..doc.len()]);
    app.key(cx, "escape");
    assert_eq!(app.selections(cx), vec![0..doc.len()]);
    app.key(cx, "escape");
    assert_eq!(app.selections(cx), vec![doc.len()..doc.len()]);
    assert_eq!(app.text(cx), doc);
}

#[gpui_kit::test]
fn preview_and_replacement_keep_original_unicode_offsets(cx: &mut TestAppContext) {
    let original = "Ａ ﬁ fi é e";
    let app = Fixture::new(cx, original);
    app.shortcut(cx, "f");
    app.input(cx, "fi");
    assert_eq!(preview(&app, cx), vec![4..7, 8..10]);
    app.shortcut(cx, "a");
    app.input(cx, "f");
    assert_eq!(preview(&app, cx), vec![8..9]);
    app.key(cx, "enter");
    cx.run_until_parked();
    assert_eq!(app.selections(cx), vec![8..9]);
    app.key(cx, "tab");
    app.input(cx, "X");
    cx.update_window(app.window.into(), |_, w, cx| w.click("rx-all", cx))
        .unwrap();
    cx.run_until_parked();
    assert_eq!(app.text(cx), "Ａ ﬁ Xi é e");
    app.render(cx);
    assert!(preview(&app, cx).is_empty());
    app.key(cx, "escape");
    app.shortcut(cx, "z");
    assert_eq!(app.text(cx), original);
}

#[gpui_kit::test]
fn replace_all_maps_selection_instead_of_jumping_to_start(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, "a aa 中 a");
    cx.update(|cx| {
        let e = app.view.read(cx).tabs[0].editor.clone();
        e.update(cx, |s, cx| {
            s.set_selected_range_with_direction(5..8, true, cx)
        });
    });
    app.shortcut(cx, "f");
    app.input(cx, "a");
    app.key(cx, "tab");
    app.input(cx, "xy");
    cx.update_window(app.window.into(), |_, w, cx| w.click("rx-all", cx))
        .unwrap();
    cx.run_until_parked();
    assert_eq!(app.text(cx), "xy xyxy 中 xy");
    assert_eq!(app.selections(cx), vec![8..11]);
    assert!(cx.update(|cx| {
        app.view.read(cx).tabs[0]
            .editor
            .read(cx)
            .is_selection_reversed()
    }));
}

#[gpui_kit::test]
fn select_next_word_skips_substrings_and_escape_simplifies(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, "sea seasonal seashore sea.");
    app.shortcut(cx, "d");
    app.shortcut(cx, "d");
    assert_eq!(app.selections(cx), vec![22..25, 0..3]);
    app.key(cx, "escape");
    assert_eq!(app.selections(cx), vec![22..25]);
    app.key(cx, "escape");
    assert_eq!(app.selections(cx), vec![25..25]);
}
