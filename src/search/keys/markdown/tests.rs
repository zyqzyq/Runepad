use super::{PAUSE, context};
use crate::{Document, ui_tests::Fixture};
use gpui_kit::{AppContext, TestAppContext};
use std::{
    ops::Range,
    sync::{Arc, OnceLock, Weak},
};

fn markdown(cx: &mut TestAppContext, text: String) -> Fixture {
    Fixture::with_tab(
        cx,
        Document {
            path: Some("notes.md".into()),
            ..Default::default()
        },
        Some(text),
    )
}

fn document(cx: &mut TestAppContext) -> Fixture {
    let filler = format!("{}\n", "plain text ".repeat(8)).repeat(380);
    markdown(cx, format!("> 中文\n> second\n\n{filler}\n- "))
}

fn select(app: &Fixture, cx: &mut TestAppContext, range: Range<usize>) {
    cx.update(|cx| {
        let editor = app.view.read(cx).tabs[0].editor.clone();
        editor.update(cx, |s, cx| s.set_selections(vec![(range, false)], cx));
    });
    cx.run_until_parked();
}

fn job(app: &Fixture, cx: &mut TestAppContext) -> Weak<OnceLock<Option<context::Blocks>>> {
    cx.update(|cx| {
        let tab = &app.view.read(cx).tabs[0];
        let state = tab.editor.read(cx);
        let len = state.text().len();
        let job = tab
            .commands
            .markdown_job(tab.revision, len, state.cursor() == len)
            .unwrap();
        Arc::downgrade(&job.result)
    })
}

#[gpui_kit::test]
fn markdown_cold_nested_numbering_and_immediate_backspace_undo(cx: &mut TestAppContext) {
    let prose = format!("{}\n", "前言".repeat(16)).repeat(180);
    let start = format!("{prose}\n1. 上层\n   1. 中文");
    let tail = format!("\n2. 下项\n\n{prose}");
    let initial = format!("{start}\n   2. 再\n   3. 尾{tail}");
    let app = markdown(cx, initial.clone());
    select(&app, cx, start.len()..start.len());
    assert!(job(&app, cx).upgrade().unwrap().get().is_none());
    app.key(cx, "enter");
    let inserted = format!("{start}\n   2. \n   3. 再\n   4. 尾{tail}");
    assert_eq!(app.text(cx), inserted);
    assert!(job(&app, cx).upgrade().unwrap().get().is_none());
    app.key(cx, "backspace");
    assert_eq!(
        app.text(cx),
        format!("{start}\n      \n   3. 再\n   4. 尾{tail}")
    );
    app.shortcut(cx, "z");
    assert_eq!(app.text(cx), inserted);
    app.shortcut(cx, "z");
    assert_eq!(app.text(cx), initial);
    assert_eq!(app.selections(cx), vec![start.len()..start.len()]);
}

#[gpui_kit::test]
fn markdown_cold_enter_respects_a_distant_open_fence(cx: &mut TestAppContext) {
    let body = format!("{}\n", "code ".repeat(20)).repeat(350);
    let start = format!("~~~\n{body}\n- literal");
    let initial = format!("{start}\n~~~");
    let app = markdown(cx, initial.clone());
    select(&app, cx, start.len()..start.len());
    assert!(job(&app, cx).upgrade().unwrap().get().is_none());
    app.key(cx, "enter");
    assert_eq!(app.text(cx), format!("{start}\n\n~~~"));
    app.shortcut(cx, "z");
    assert_eq!(app.text(cx), initial);
}

#[gpui_kit::test]
fn markdown_reuses_blocks_across_rows_and_keeps_eof_separate(cx: &mut TestAppContext) {
    let app = document(cx);
    app.key(cx, "end");
    let body = job(&app, cx);
    assert!(body.upgrade().unwrap().get().is_none());
    cx.executor().advance_clock(PAUSE);
    cx.run_until_parked();
    assert!(matches!(body.upgrade().unwrap().get(), Some(Some(_))));
    app.key(cx, "down");
    assert!(body.ptr_eq(&job(&app, cx)));

    let text = app.text(cx);
    select(&app, cx, text.len()..text.len());
    let end = job(&app, cx);
    assert!(!body.ptr_eq(&end));
    cx.executor().advance_clock(PAUSE);
    cx.run_until_parked();
    assert!(matches!(end.upgrade().unwrap().get(), Some(Some(_))));
    assert!(body.upgrade().is_some());
    app.key(cx, "enter");
    assert_eq!(app.text(cx), text.strip_suffix("- ").unwrap());
    assert!(body.upgrade().is_none() && end.upgrade().is_none());
    app.shortcut(cx, "z");
    assert_eq!(app.text(cx), text);
}

#[gpui_kit::test]
fn markdown_revokes_pending_jobs_on_equal_length_edit_and_tab_switch(cx: &mut TestAppContext) {
    let app = document(cx);
    app.key(cx, "end");
    let quote = job(&app, cx);
    select(&app, cx, 0..1);
    app.input(cx, "-");
    assert!(quote.upgrade().is_none());
    app.key(cx, "end");
    let pending = job(&app, cx);
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            s.new_tab(w, cx);
            s.activate(0, w, cx);
        });
    })
    .unwrap();
    assert!(pending.upgrade().is_none());
    cx.executor().advance_clock(PAUSE);
    cx.run_until_parked();
    assert!(matches!(
        job(&app, cx).upgrade().unwrap().get(),
        Some(Some(_))
    ));
    app.key(cx, "enter");
    assert!(app.text(cx).starts_with("- 中文\n- \n> second"));
}
