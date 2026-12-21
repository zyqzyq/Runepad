use crate::ui_tests::Fixture;
use crate::{Layout, Saved, Snapshot, session, storage};
use gpui_kit::{AppContext, TestAppContext};
use std::fs;

#[gpui_kit::test]
fn dialog_blocks_nested_prompts_and_ignores_changed_drafts(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, "before");
    let (send, receive) = async_channel::bounded(1);
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            let (id, rev) = (s.tabs[0].id, s.tabs[0].revision);
            s.show_dialog(
                w,
                cx,
                async move { receive.recv().await.unwrap() },
                move |this, (), _, _| {
                    assert!(!this.native_dialog);
                    assert_eq!(this.dialog_tab(id, rev), None);
                    this.notice = Some("stale".into());
                },
            );
            s.show_dialog(w, cx, async {}, |_, _, _, _| panic!("nested prompt"));
            assert!(s.native_dialog);
            assert!(!s.flush(cx));
            s.request_close(0, w, cx);
        });
    })
    .unwrap();
    cx.run_until_parked();
    app.input(cx, "edited ");
    send.try_send(()).unwrap();
    cx.run_until_parked();
    cx.update(|cx| {
        let s = app.view.read(cx);
        assert_eq!(s.notice.as_deref(), Some("stale"));
        assert!(s.tabs[0].dirty);
    });
    assert_eq!(app.text(cx), "edited before");
}

#[gpui_kit::test]
fn save_as_over_limit_moves_the_write_baseline_to_the_new_name(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("original.txt");
    let copy = dir.path().join("copy.txt");
    fs::write(&source, "original").unwrap();
    let doc = storage::read(&source).unwrap().0;
    let body = format!("{:<63}\n", "sample").repeat(storage::OPEN_LIMIT as usize / 128);
    let app = Fixture::with_tab(cx, doc, Some(body));
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            s.convert_encoding("UTF-16 LE", w, cx);
            s.write_to(0, copy.clone(), false, None, w, cx);
        });
    })
    .unwrap();
    cx.run_until_parked();
    cx.update(|cx| {
        let s = app.view.read(cx);
        assert_eq!(s.tabs[0].doc.path, Some(copy.canonicalize().unwrap()));
        assert!(s.tabs[0].doc.over_open_limit && !s.tabs[0].dirty);
        assert!(s.notice.as_ref().is_some_and(|n| n.contains("10 MiB")));
    });
    assert_eq!(fs::metadata(&copy).unwrap().len(), storage::OPEN_LIMIT + 2);
    app.input(cx, "x");
    app.shortcut(cx, "s");
    assert_eq!(fs::metadata(&copy).unwrap().len(), storage::OPEN_LIMIT + 4);
    assert_eq!(fs::read(&source).unwrap(), b"original");
}

#[gpui_kit::test]
fn restart_only_restores_positions_for_the_same_body(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("view.txt");
    fs::write(&file, "original").unwrap();
    let doc = storage::read(&file).unwrap().0;
    let saved = || Snapshot {
        version: 1,
        layout: Layout {
            views: vec![session::ViewState {
                selections: vec![(1..5, true)],
                scroll: (0., -120.),
            }],
            ..Default::default()
        },
        tabs: vec![Saved {
            doc: doc.clone(),
            draft: None,
            position: (0, 2),
        }],
    };
    let unchanged = Fixture::with_snapshot(cx, saved());
    assert_eq!(unchanged.selections(cx), vec![1..5]);
    fs::write(&file, "external").unwrap();
    let changed = Fixture::with_snapshot(cx, saved());
    assert_eq!(changed.text(cx), "external");
    assert_eq!(changed.selections(cx), vec![0..0]);
    let mut draft = saved();
    draft.tabs[0].draft = Some("unsaved".into());
    draft.tabs[0].doc.fingerprint = None;
    let local = Fixture::with_snapshot(cx, draft);
    assert_eq!(local.text(cx), "unsaved");
    assert_eq!(local.selections(cx), unchanged.selections(cx));
}

#[gpui_kit::test]
fn placeholder_blocks_typing_commands_and_format_until_reopen(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("missing.rs");
    fs::write(&path, "old").unwrap();
    let doc = storage::read(&path).unwrap().0;
    fs::remove_file(&path).unwrap();
    let app = Fixture::with_tab(cx, doc, None);
    app.input(cx, "typed");
    app.shortcut(cx, "/");
    app.shortcut(cx, "enter");
    app.key(cx, "enter");
    app.shortcut(cx, "s");
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            s.set_eol("CRLF", w, cx);
            s.convert_encoding("UTF-16 BE", w, cx);
            assert!(s.tabs[0].placeholder());
            assert_eq!(s.tabs[0].doc.encoding, "UTF-8");
            assert_eq!(s.tabs[0].doc.eol, "LF");
            assert!(s.snapshot(cx).tabs[0].draft.is_none());
            assert!(!path.exists());
            fs::write(&path, "returned").unwrap();
            s.open_recent(path.clone(), w, cx);
        })
    })
    .unwrap();
    cx.run_until_parked();
    app.render(cx);
    assert_eq!(app.text(cx), "returned");
    app.input(cx, "edit ");
    assert_eq!(app.text(cx), "edit returned");
    assert_eq!(fs::read(&path).unwrap(), b"returned");
}

#[gpui_kit::test]
fn reopening_a_dirty_tab_rechecks_the_disk_even_without_a_watch_event(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    // The recent path need not have the same spelling as the saved path.
    let file = dir.path().join(".").join("dirty.txt");
    fs::write(&file, "disk").unwrap();
    let doc = storage::read(&file).unwrap().0;
    let app = Fixture::with_tab(cx, doc.clone(), None);
    app.input(cx, "mine ");
    fs::remove_file(&file).unwrap();
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view
            .update(cx, |s, cx| s.open_recent(file.clone(), w, cx));
    })
    .unwrap();
    cx.run_until_parked();
    cx.update(|cx| {
        let s = app.view.read(cx);
        assert!(
            s.tabs[0].baseline.is_none(),
            "No missing-file check after recent open: {:?}",
            s.notice
        );
        assert_eq!(s.tabs[0].doc.fingerprint, doc.fingerprint);
        assert!(s.tabs[0].dirty);
    });
    fs::write(&file, [b'x', 0, 1]).unwrap();
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            s.notice = None;
            s.open(vec![file.clone()], w, cx);
        });
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(app.text(cx), "mine disk");
    cx.update(|cx| {
        let s = app.view.read(cx);
        assert_eq!(s.tabs.len(), 1);
        assert!(
            s.notice
                .as_ref()
                .is_some_and(|n| n.contains("Read failed") || n.contains("读取失败"))
        );
    });
    assert_eq!(fs::read(&file).unwrap(), [b'x', 0, 1]);
}

#[gpui_kit::test]
fn reopening_in_a_batch_flags_an_external_rewrite_without_replacing_the_draft(
    cx: &mut TestAppContext,
) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("dirty.txt");
    let last = dir.path().join("other.txt");
    fs::write(&file, "disk").unwrap();
    fs::write(&last, "last").unwrap();
    let doc = storage::read(&file).unwrap().0;
    let app = Fixture::with_tab(cx, doc.clone(), None);
    app.input(cx, "mine ");
    fs::write(&file, "external").unwrap();
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view
            .update(cx, |s, cx| s.open(vec![file.clone(), last], w, cx));
    })
    .unwrap();
    cx.run_until_parked();
    cx.update(|cx| {
        let s = app.view.read(cx);
        assert_eq!(s.layout.active, 1);
        assert_eq!(s.tabs.len(), 2);
        let tab = &s.tabs[0];
        assert!(tab.dirty && tab.baseline.is_none());
        assert_eq!(tab.doc.fingerprint, doc.fingerprint);
        assert_eq!(tab.editor.read(cx).text().to_string(), "mine disk");
    });
    assert_eq!(fs::read(&file).unwrap(), b"external");
}

#[gpui_kit::test]
fn opening_a_hard_link_saves_to_the_requested_directory_entry(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("first.txt");
    let alias = dir.path().join("second.txt");
    fs::write(&source, "body").unwrap();
    fs::hard_link(&source, &alias).unwrap();
    let app = Fixture::with_tab(cx, storage::read(&source).unwrap().0, None);
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            s.open(vec![alias.clone(), alias.clone()], w, cx)
        });
    })
    .unwrap();
    cx.run_until_parked();
    app.render(cx);
    cx.update(|cx| {
        let s = app.view.read(cx);
        assert_eq!(s.tabs.len(), 2);
        assert_eq!(
            s.tabs[s.layout.active].doc.path,
            Some(alias.canonicalize().unwrap())
        );
    });
    app.input(cx, "new ");
    app.shortcut(cx, "s");
    assert_eq!(fs::read(&alias).unwrap(), b"new body");
    assert_eq!(fs::read(&source).unwrap(), b"body");
}

#[gpui_kit::test]
fn oversize_save_watch_draft_restart_and_external_edit(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("large.txt");
    let body = format!("{:<63}\n", "Runepad").repeat(storage::OPEN_LIMIT as usize / 64);
    fs::write(&path, &body).unwrap();
    let app = Fixture::with_tab(cx, storage::read(&path).unwrap().0, None);
    app.input(cx, "x");
    app.shortcut(cx, "s");
    assert_eq!(fs::metadata(&path).unwrap().len(), storage::OPEN_LIMIT + 1);
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            assert!(s.notice.as_ref().is_some_and(|n| n.contains("10 MiB")));
            s.read_again(0, false, None, w, cx);
        })
    })
    .unwrap();
    cx.run_until_parked();
    cx.update(|cx| assert!(!app.view.read(cx).tabs[0].dirty));
    app.input(cx, "y");
    let saved = cx.update(|cx| {
        app.view.update(cx, |s, cx| {
            assert!(s.flush(cx));
            s.store().unwrap().load().unwrap()
        })
    });
    let restored = Fixture::with_snapshot(cx, saved);
    assert!(restored.text(cx).strip_prefix("xy") == Some(body.as_str()));
    restored.shortcut(cx, "s");
    assert_eq!(fs::metadata(&path).unwrap().len(), storage::OPEN_LIMIT + 2);
    cx.update(|cx| assert!(!restored.view.read(cx).tabs[0].dirty));
    restored.input(cx, "z");
    fs::write(&path, "external").unwrap();
    restored.shortcut(cx, "s");
    assert_eq!(fs::read(&path).unwrap(), b"external");
    assert!(restored.text(cx).strip_prefix("xyz") == Some(body.as_str()));
    cx.update(|cx| assert!(restored.view.read(cx).tabs[0].dirty));
}
