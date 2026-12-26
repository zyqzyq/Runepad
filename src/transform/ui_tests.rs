use super::{Op, Request};
use crate::ui_tests::Fixture;
use gpui_kit::{AppContext, EntityInputHandler, TestAppContext};

fn run(app: &Fixture, cx: &mut TestAppContext, op: Op) {
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            let tab = &s.tabs[s.layout.active];
            s.transform((tab.id, tab.revision), op, "Test", w, cx);
        });
    })
    .unwrap();
    cx.run_until_parked();
    app.render(cx);
}

#[gpui_kit::test]
fn transforms_are_atomic_and_keep_json_tokens(cx: &mut TestAppContext) {
    let input = r#"示例 {"z":1, "a": 1e+9000, "z": 0} 后"#;
    let app = Fixture::new(cx, input);
    let editor = cx.update(|cx| app.view.read(cx).tabs[0].editor.clone());
    cx.update(|cx| {
        editor.update(cx, |state, cx| {
            state.set_selected_range_with_direction(
                "示例 ".len()..input.len() - " 后".len(),
                true,
                cx,
            );
        })
    });
    run(&app, cx, Op::Compact);
    assert_eq!(app.text(cx), r#"示例 {"z":1,"a":1e+9000,"z":0} 后"#);
    assert!(cx.update(|cx| editor.read(cx).is_selection_reversed()));
    app.shortcut(cx, "z");
    assert_eq!(app.text(cx), input);
    run(&app, cx, Op::Validate);
    assert_eq!(app.text(cx), input);
}

#[gpui_kit::test]
fn whole_lines_stop_before_a_selection_ending_on_another_line(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, "before\nid2\nid2\nid1\nafter");
    let editor = cx.update(|cx| app.view.read(cx).tabs[0].editor.clone());
    cx.update(|cx| editor.update(cx, |s, cx| s.set_selected_range(8..19, cx)));
    run(&app, cx, Op::Dedup);
    assert_eq!(app.text(cx), "before\nid2\nid1\nafter");
    app.shortcut(cx, "z");
    assert_eq!(app.text(cx), "before\nid2\nid2\nid1\nafter");
}

#[gpui_kit::test]
fn rectangle_and_numbering_cover_graphemes_in_document_order(cx: &mut TestAppContext) {
    let input = "x中!\nx🙂!\nx12!";
    let app = Fixture::new(cx, input);
    let editor = cx.update(|cx| app.view.read(cx).tabs[0].editor.clone());
    cx.update(|cx| editor.update(cx, |s, cx| s.set_selected_range(1..input.len() - 1, cx)));
    run(&app, cx, Op::Rectangle);
    let mut ranges = app.selections(cx);
    ranges.sort_by_key(|r| r.start);
    assert_eq!(
        ranges.into_iter().map(|r| &input[r]).collect::<Vec<_>>(),
        ["中", "🙂", "12"]
    );
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            let tab = &s.tabs[0];
            Request {
                target: (tab.id, tab.revision),
                serial: tab.transform_request,
                discard: tab.discard_generation,
                selections: editor.read(cx).selections(),
                op: Op::Number,
            }
            .run(["10".into(), "5".into()], s, w, cx);
        });
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(app.text(cx), "x10!\nx15!\nx20!");
    app.shortcut(cx, "z");
    assert_eq!(app.text(cx), input);
}

#[gpui_kit::test]
fn transforms_reject_stale_selections_and_ime_preedit(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, "hello");
    let editor = cx.update(|cx| app.view.read(cx).tabs[0].editor.clone());
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            let tab = &s.tabs[0];
            s.transform((tab.id, tab.revision), Op::Upper, "Test", w, cx);
            editor.update(cx, |state, cx| state.set_selected_range(0..2, cx));
        });
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(app.text(cx), "hello");
    cx.update_window(app.window.into(), |_, w, cx| {
        editor.update(cx, |s, cx| {
            s.replace_and_mark_text_in_range(None, "zhong", Some(5..5), w, cx)
        });
    })
    .unwrap();
    let before = app.text(cx);
    run(&app, cx, Op::Upper);
    assert_eq!(app.text(cx), before);
    assert!(cx.update(|cx| editor.read(cx).is_composing()));
}

#[gpui_kit::test]
fn line_join_dialog_honors_apply_and_cancel(cx: &mut TestAppContext) {
    use gpui_kit::test::TestWindowExt;
    let app = Fixture::new(cx, "a\nb\nc");
    run(&app, cx, Op::Join);
    app.render(cx);
    cx.update_window(app.window.into(), |_, w, cx| w.click("cancel", cx))
        .unwrap();
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(300));
    cx.run_until_parked();
    app.render(cx);
    assert_eq!(app.text(cx), "a\nb\nc");
    run(&app, cx, Op::Join);
    app.render(cx);
    cx.update_window(app.window.into(), |_, w, cx| w.click("ok", cx))
        .unwrap();
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(300));
    cx.run_until_parked();
    app.render(cx);
    assert_eq!(app.text(cx), "a, b, c");
    app.shortcut(cx, "z");
    assert_eq!(app.text(cx), "a\nb\nc");
}
