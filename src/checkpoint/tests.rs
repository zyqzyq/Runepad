use crate::{Snapshot, storage, ui_tests::Fixture};
use gpui_kit::{AppContext, EntityInputHandler, TestAppContext};
use std::{fs, time::Duration};

fn hold_writer(app: &Fixture, cx: &mut TestAppContext) -> async_channel::Sender<()> {
    let (tx, rx) = async_channel::bounded(1);
    cx.update(|cx| app.view.update(cx, |s, _| s.checkpoints.writing = Some(rx)));
    tx
}

fn request_exit(app: &Fixture, cx: &mut TestAppContext) {
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| assert!(!s.request_exit(w, cx)));
    })
    .unwrap();
    cx.run_until_parked();
}

fn advance(cx: &mut TestAppContext) {
    cx.executor().advance_clock(Duration::from_millis(800));
    cx.run_until_parked();
}

fn saved(app: &Fixture) -> Snapshot<String> {
    serde_json::from_slice(&fs::read(app._home.path().join("session.json")).unwrap()).unwrap()
}

#[gpui_kit::test]
fn slow_writer_coalesces_expired_timers_before_taking_the_next_snapshot(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, "");
    let writer = hold_writer(&app, cx);
    for edit in ["one", "二", "🙂"] {
        app.input(cx, edit);
        advance(cx);
        assert!(!app._home.path().join("session.json").exists());
    }
    drop(writer);
    cx.run_until_parked();
    assert_eq!(saved(&app).tabs[0].draft.as_deref(), Some("one二🙂"));
    assert!(!app._home.path().join("session.previous.json").exists());
}

#[gpui_kit::test]
fn exit_supersedes_a_tab_close_and_protects_its_last_copy(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("last.txt");
    fs::write(&path, "only copy").unwrap();
    let app = Fixture::with_tab(cx, storage::read(&path).unwrap().0, None);
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            s.request_close(0, w, cx);
            assert!(s.tabs[0].pending_close.is_some());
            fs::remove_file(&path).unwrap();
            assert!(!s.request_exit(w, cx));
            assert!(s.tabs[0].pending_close.is_none());
        });
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(saved(&app).tabs[0].draft.as_deref(), Some("only copy"));
    assert!(cx.update_window(app.window.into(), |_, _, _| ()).is_err());
}

#[gpui_kit::test]
fn duplicate_exit_waits_for_the_writer_and_durable_latest_draft(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, "");
    let writer = hold_writer(&app, cx);
    app.input(cx, "latest");
    request_exit(&app, cx);
    let generation = cx.update(|cx| app.view.read(cx).checkpoints.generation);
    request_exit(&app, cx);
    cx.update(|cx| assert_eq!(app.view.read(cx).checkpoints.generation, generation));
    assert!(!app._home.path().join("session.json").exists());
    drop(writer);
    cx.run_until_parked();
    assert_eq!(saved(&app).tabs[0].draft.as_deref(), Some("latest"));
    assert!(cx.update_window(app.window.into(), |_, _, _| ()).is_err());
}

#[gpui_kit::test]
fn preedit_started_during_exit_keeps_the_window_and_waits_for_commit(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, "");
    app.input(cx, "a");
    advance(cx);
    let writer = hold_writer(&app, cx);
    request_exit(&app, cx);
    let editor = cx.update(|cx| app.view.read(cx).tabs[0].editor.clone());
    cx.update_window(app.window.into(), |_, w, cx| {
        editor.update(cx, |e, cx| {
            e.replace_and_mark_text_in_range(None, "zhong", Some(5..5), w, cx)
        });
    })
    .unwrap();
    drop(writer);
    cx.run_until_parked();
    advance(cx);
    cx.update(|cx| assert!(!app.view.read(cx).checkpoints.closing));
    assert_eq!(saved(&app).tabs[0].draft.as_deref(), Some("a"));
    cx.update_window(app.window.into(), |_, w, cx| {
        editor.update(cx, |e, cx| e.replace_text_in_range(None, "中", w, cx));
    })
    .unwrap();
    cx.run_until_parked();
    advance(cx);
    assert_eq!(saved(&app).tabs[0].draft.as_deref(), Some("a中"));
}

#[gpui_kit::test]
fn interrupted_exit_keeps_both_a_missing_background_file_and_new_edits(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("first.txt");
    fs::write(&path, "only copy").unwrap();
    let app = Fixture::with_tab(cx, storage::read(&path).unwrap().0, None);
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| s.new_tab(w, cx));
    })
    .unwrap();
    app.render(cx);
    let writer = hold_writer(&app, cx);
    fs::remove_file(&path).unwrap();
    request_exit(&app, cx);
    app.input(cx, "second");
    drop(writer);
    cx.run_until_parked();
    app.render(cx);
    advance(cx);
    let state = saved(&app);
    assert_eq!(state.tabs[0].draft.as_deref(), Some("only copy"));
    assert_eq!(state.tabs[1].draft.as_deref(), Some("second"));
    assert_eq!(app.text(cx), "second");
    cx.update(|cx| assert!(!app.view.read(cx).checkpoints.closing));
}

#[gpui_kit::test]
fn failed_exit_keeps_the_window_and_retries_without_closing_it(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, "");
    app.input(cx, "before");
    advance(cx);
    let blocked = app._home.path().join("session.previous.json");
    fs::create_dir(&blocked).unwrap();
    app.input(cx, " after");
    request_exit(&app, cx);
    cx.update(|cx| {
        let s = app.view.read(cx);
        assert!(s.checkpoint_error.is_some());
        assert!(!s.checkpoints.closing);
    });
    assert_eq!(saved(&app).tabs[0].draft.as_deref(), Some("before"));
    fs::remove_dir(&blocked).unwrap();
    advance(cx);
    app.render(cx);
    assert_eq!(saved(&app).tabs[0].draft.as_deref(), Some("before after"));
    cx.update(|cx| assert!(app.view.read(cx).checkpoint_error.is_none()));
}
