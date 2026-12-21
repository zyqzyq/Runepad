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
