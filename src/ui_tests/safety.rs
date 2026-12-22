use super::*;
use std::{fs, time::Duration};

fn advance(cx: &mut TestAppContext, ms: u64) {
    cx.executor().advance_clock(Duration::from_millis(ms));
    cx.run_until_parked();
}

#[gpui_kit::test]
fn blocked_close_retries_the_latest_draft_without_another_keystroke(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, "");
    let file = app._home.path().join("session.json");
    app.input(cx, "saved");
    advance(cx, 800);
    let first = fs::read(&file).unwrap();
    let blocked = app._home.path().join("session.previous.json");
    fs::create_dir(&blocked).unwrap();
    app.input(cx, "新🙂");
    advance(cx, 800);
    assert_eq!(fs::read(&file).unwrap(), first);
    cx.update(|cx| assert!(app.view.read(cx).checkpoint_error.is_some()));
    cx.update(|cx| assert!(!app.view.update(cx, |s, cx| s.flush(cx))));
    fs::remove_dir(&blocked).unwrap();
    advance(cx, 4000);
    let saved: Snapshot<String> = serde_json::from_slice(&fs::read(file).unwrap()).unwrap();
    assert_eq!(saved.tabs[0].draft.as_deref(), Some("saved新🙂"));
    assert_eq!(fs::read(blocked).unwrap(), first);
    cx.update(|cx| assert!(app.view.read(cx).checkpoint_error.is_none()));
}

#[gpui_kit::test]
fn failed_autosave_recovers_while_idle_after_multiple_failures(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, "");
    let file = app._home.path().join("session.json");
    app.input(cx, "first");
    advance(cx, 800);
    let first = fs::read(&file).unwrap();
    let blocked = app._home.path().join("session.previous.json");
    fs::create_dir(&blocked).unwrap();
    app.input(cx, " second");
    advance(cx, 800);
    advance(cx, 3100);
    cx.update(|cx| assert!(app.view.read(cx).checkpoint_error.is_some()));
    assert_eq!(fs::read(&file).unwrap(), first);
    fs::remove_dir(&blocked).unwrap();
    advance(cx, 10100);
    let saved: Snapshot<String> = serde_json::from_slice(&fs::read(file).unwrap()).unwrap();
    assert_eq!(saved.tabs[0].draft.as_deref(), Some("first second"));
    assert_eq!(fs::read(blocked).unwrap(), first);
    cx.update(|cx| assert!(app.view.read(cx).checkpoint_error.is_none()));
}

#[gpui_kit::test]
fn checkpoint_retry_respects_ime_and_never_loses_a_newer_generation(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, "");
    let file = app._home.path().join("session.json");
    let blocked = app._home.path().join("session.previous.json");
    app.input(cx, "first");
    advance(cx, 800);
    let first = fs::read(&file).unwrap();
    fs::create_dir(&blocked).unwrap();
    app.input(cx, "second");
    advance(cx, 800);
    app.input(cx, "third");
    cx.update(|cx| assert!(app.view.read(cx).checkpoint_error.is_some()));
    advance(cx, 800);
    fs::remove_dir(&blocked).unwrap();
    cx.update_window(app.window.into(), |_, w, cx| {
        let editor = app.view.read(cx).tabs[0].editor.clone();
        editor.update(cx, |state, cx| {
            state.replace_and_mark_text_in_range(None, "zhong", Some(5..5), w, cx);
        });
    })
    .unwrap();
    advance(cx, 4000);
    assert_eq!(fs::read(&file).unwrap(), first);
    cx.update_window(app.window.into(), |_, w, cx| {
        let editor = app.view.read(cx).tabs[0].editor.clone();
        editor.update(cx, |state, cx| {
            state.replace_text_in_range(None, "中", w, cx);
        });
    })
    .unwrap();
    advance(cx, 800);
    advance(cx, 45000);
    let saved: Snapshot<String> = serde_json::from_slice(&fs::read(file).unwrap()).unwrap();
    assert_eq!(saved.tabs[0].draft.as_deref(), Some("firstsecondthird中"));
    assert_eq!(fs::read(blocked).unwrap(), first);
    cx.update(|cx| assert!(app.view.read(cx).checkpoint_error.is_none()));
}

#[cfg(windows)]
#[gpui_kit::test]
fn exclusive_lock_during_exit_keeps_loaded_text_in_the_checkpoint(cx: &mut TestAppContext) {
    use std::os::windows::fs::OpenOptionsExt;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("锁定文件.txt");
    fs::write(&path, "唯一可读的正文").unwrap();
    let doc = crate::storage::read(&path).unwrap().0;
    let app = Fixture::with_tab(cx, doc, None);
    let lock = fs::File::options()
        .read(true)
        .share_mode(0)
        .open(&path)
        .unwrap();
    let saved = cx.update(|cx| {
        app.view.update(cx, |s, cx| {
            assert!(s.flush(cx));
            s.store().unwrap().load().unwrap()
        })
    });
    drop(lock);
    assert_eq!(saved.tabs[0].draft.as_deref(), Some("唯一可读的正文"));
}

#[gpui_kit::test]
fn closing_before_the_watch_event_keeps_text_if_only_the_bom_remains(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    for signature in [&[0xef, 0xbb, 0xbf][..], &[0xff, 0xfe], &[0xfe, 0xff]] {
        let path = dir.path().join("short.txt");
        fs::write(&path, "original").unwrap();
        let app = Fixture::with_tab(cx, crate::storage::read(&path).unwrap().0, None);
        fs::write(&path, signature).unwrap();
        assert!(crate::has_disk_copy(&path, false));
        let saved = cx.update(|cx| {
            app.view.update(cx, |s, cx| {
                assert!(s.flush(cx));
                s.store().unwrap().load().unwrap()
            })
        });
        assert_eq!(saved.tabs[0].draft.as_deref(), Some("original"));
        assert_eq!(fs::read(&path).unwrap(), signature);
        fs::write(&path, "中").unwrap();
        assert!(crate::has_disk_copy(&path, true));
        fs::write(&path, "hi").unwrap();
        assert!(crate::has_disk_copy(&path, true));
    }
}

#[gpui_kit::test]
fn hundred_drafts_survive_reorder_background_undo_and_restart(cx: &mut TestAppContext) {
    let saved = Snapshot {
        version: 1,
        layout: Layout {
            active: 99,
            ..Default::default()
        },
        tabs: (0..100)
            .map(|n| Saved {
                doc: Document::default(),
                draft: Some(if n == 17 {
                    String::new()
                } else {
                    format!("稿件 {n} 🙂\n")
                }),
                position: (0, 0),
            })
            .collect(),
    };
    let app = Fixture::with_snapshot(cx, saved);
    let activate = |cx: &mut TestAppContext, index| {
        cx.update_window(app.window.into(), |_, w, cx| {
            app.view.update(cx, |s, cx| s.activate(index, w, cx))
        })
        .unwrap();
        app.render(cx);
    };
    app.input(cx, "尾");
    activate(cx, 40);
    app.input(cx, "中");
    activate(cx, 0);
    app.input(cx, "首");
    activate(cx, 40);
    app.shortcut(cx, "z");
    assert_eq!(app.text(cx), "稿件 40 🙂\n");
    activate(cx, 99);
    let checkpoint = cx.update(|cx| {
        app.view.update(cx, |s, cx| {
            s.reorder_tab(s.tabs[99].id, s.tabs[0].id, cx);
            assert_eq!(s.layout.active, 0);
            assert!(s.flush(cx));
            s.store().unwrap().load().unwrap()
        })
    });
    let reopened = Fixture::open(cx, checkpoint);
    cx.update(|cx| {
        let s = reopened.view.read(cx);
        assert_eq!(s.tabs.len(), 100);
        assert_eq!(s.layout.active, 0);
        for (i, t) in s.tabs.iter().enumerate() {
            let n = (i + 99) % 100;
            let prefix = match n {
                99 => "尾",
                0 => "首",
                _ => "",
            };
            let expected = if n == 17 {
                String::new()
            } else {
                format!("{prefix}稿件 {n} 🙂\n")
            };
            assert!(t.dirty);
            assert_eq!(t.editor.read(cx).text().to_string(), expected, "tab {i}");
        }
    });
}
