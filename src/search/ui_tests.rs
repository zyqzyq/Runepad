use super::*;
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
    for id in ["rx-select", "rx-prev", "rx-next", "rx-replace", "rx-all"] {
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
