use crate::{Document, Layout, Saved, Snapshot, storage, ui_tests::Fixture};
use gpui_kit::{AppContext, EntityInputHandler, TestAppContext};
use std::{sync::Arc, time::Duration};

fn settle(cx: &mut TestAppContext) {
    cx.executor().advance_clock(Duration::from_millis(400));
    cx.run_until_parked();
}

#[gpui_kit::test]
fn restored_tabs_only_count_the_active_revision(cx: &mut TestAppContext) {
    let saved = Snapshot {
        version: 1,
        layout: Layout::default(),
        tabs: (0..32)
            .map(|i| Saved {
                doc: Document::default(),
                position: (0, 1),
                draft: Some(format!("中文 note{i}")),
            })
            .collect(),
    };
    let app = Fixture::with_snapshot(cx, saved);
    settle(cx);
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            assert_eq!(s.tabs[0].words, Some(3));
            assert!(s.tabs[1..].iter().all(|t| t.words.is_none()));
            assert!(
                s.tabs
                    .iter()
                    .all(|t| t.editor.read(cx).cursor() == "中".len())
            );
            assert!(
                s.tabs
                    .iter()
                    .all(|t| t.counter.committed() == t.editor.read(cx).text())
            );
            assert!(s.word_count.is_none());
            s.activate(1, w, cx);
            let first = Arc::downgrade(&s.word_count.as_ref().unwrap()._owner);
            s.activate(2, w, cx);
            s.activate(1, w, cx);
            assert!(first.upgrade().is_none());
        });
    })
    .unwrap();
    app.input(cx, "two words ");
    settle(cx);
    cx.update(|cx| {
        let s = app.view.read(cx);
        assert_eq!(s.tabs[1].words, Some(5));
        assert!(s.tabs[2..].iter().all(|t| t.words.is_none()));
        assert!(s.word_count.is_none());
    });
    app.input(cx, "新");
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            assert_eq!(s.tabs[1].words, Some(6));
            s.activate(0, w, cx);
            assert_eq!(s.tabs[0].words, Some(3));
            assert!(s.word_count.is_none());
        });
    })
    .unwrap();
}

#[gpui_kit::test]
fn cancelling_the_visible_count_keeps_background_undo_verification(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("words.txt");
    std::fs::write(&path, "original").unwrap();
    let doc = storage::read(&path).unwrap().0;
    let app = Fixture::with_tab(cx, doc, None);
    app.input(cx, "edit ");
    app.shortcut(cx, "z");
    assert_eq!(app.text(cx), "original");
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            assert!(s.tabs[0].dirty && s.tabs[0].save_point_check.is_some());
            s.new_tab(w, cx);
            assert!(s.word_count.is_none());
            assert_eq!(s.tabs[1].words, Some(0));
        });
    })
    .unwrap();
    settle(cx);
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            assert!(!s.tabs[0].dirty);
            assert!(s.tabs[0].save_point_check.is_none());
            assert!(s.tabs[0].words.is_none());
            assert!(s.snapshot(cx).tabs[0].draft.is_none());
            s.activate(0, w, cx);
        });
    })
    .unwrap();
    settle(cx);
    assert_eq!(app.text(cx), "original");
    cx.update(|cx| assert_eq!(app.view.read(cx).tabs[0].words, Some(1)));
}

#[gpui_kit::test]
fn save_completion_during_preedit_checks_only_committed_text(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("preedit.txt");
    std::fs::write(&path, "old").unwrap();
    let doc = storage::read(&path).unwrap().0;
    let app = Fixture::with_tab(cx, doc.clone(), None);
    app.input(cx, "中");
    let (rev, snapshot) = cx.update(|cx| {
        let tab = &app.view.read(cx).tabs[0];
        (tab.revision, tab.editor.read(cx).text().clone())
    });
    let target = storage::select(&doc, &path).unwrap();
    let written = storage::write(&doc, target, &snapshot.to_string()).unwrap();
    app.shortcut(cx, "z");
    assert_eq!(app.text(cx), "old");

    // Only the IME candidate matches what the writer saved. Cancelling it
    // at an empty caret does not emit a second Change event.
    cx.update_window(app.window.into(), |_, w, cx| {
        let editor = app.view.read(cx).tabs[0].editor.clone();
        editor.update(cx, |s, cx| {
            s.replace_and_mark_text_in_range(None, "中", Some(1..1), w, cx);
        });
    })
    .unwrap();
    assert_eq!(app.text(cx), "中old");
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            assert!(s.composing(cx));
            assert!(!s.complete_write(0, written, snapshot, rev, w, cx));
        });
    })
    .unwrap();
    cancel_and_assert_draft(&app, cx);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "中old");
}

#[gpui_kit::test]
fn queued_change_keeps_its_snapshot_before_the_first_recount(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("queued.txt");
    std::fs::write(&path, "中old").unwrap();
    let app = Fixture::with_tab(cx, storage::read(&path).unwrap().0, None);
    cx.update_window(app.window.into(), |_, w, cx| {
        let tab = &app.view.read(cx).tabs[0];
        assert_eq!(tab.words, None);
        let editor = tab.editor.clone();
        editor.update(cx, |s, cx| {
            s.replace_text_in_range(Some(0..1), "", w, cx);
            s.replace_and_mark_text_in_range(None, "中", Some(1..1), w, cx);
        });
    })
    .unwrap();
    assert_eq!(app.text(cx), "中old");
    cx.update(|cx| {
        let tab = &app.view.read(cx).tabs[0];
        assert_eq!(tab.counter.committed().to_string(), "old");
    });
    cancel_and_assert_draft(&app, cx);
}

fn cancel_and_assert_draft(app: &Fixture, cx: &mut TestAppContext) {
    cx.update_window(app.window.into(), |_, w, cx| {
        let editor = app.view.read(cx).tabs[0].editor.clone();
        editor.update(cx, |s, cx| {
            s.replace_and_mark_text_in_range(None, "", None, w, cx);
        });
    })
    .unwrap();
    settle(cx);
    assert_eq!(app.text(cx), "old");
    cx.update(|cx| {
        let s = app.view.read(cx);
        assert!(!s.composing(cx));
        assert!(s.tabs[0].dirty);
        assert_eq!(
            s.snapshot(cx).tabs[0].draft.as_ref().unwrap().to_string(),
            "old"
        );
        assert_eq!(s.tabs[0].words, Some(1));
    });
}
