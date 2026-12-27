use super::*;
use crate::files::Batch;
use gpui_kit::{EntityInputHandler, Focusable};

#[gpui_kit::test]
fn pending_batch_close_stops_on_an_edit_before_the_disk_check_returns(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("first.txt");
    fs::write(&path, "before").unwrap();
    let app = Fixture::with_tab(cx, storage::read(&path).unwrap().0, None);
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            s.new_tab(w, cx);
            s.close_many(vec![s.tabs[0].id, s.tabs[1].id], w, cx);
            assert!(s.tabs[0].pending_close.is_some());
            s.tabs[0].editor.update(cx, |e, cx| e.insert("new ", w, cx));
        });
    })
    .unwrap();
    cx.run_until_parked();
    cx.update(|cx| {
        let s = app.view.read(cx);
        assert_eq!(s.tabs.len(), 2);
        assert!(s.tabs[0].dirty && s.tabs[0].pending_close.is_none() && !s.native_dialog);
        assert_eq!(s.tabs[0].editor.read(cx).text().to_string(), "new before");
    });
}

#[gpui_kit::test]
fn pending_close_stops_if_composition_starts_in_another_tab(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("first.txt");
    fs::write(&path, "keep").unwrap();
    let app = Fixture::with_tab(cx, storage::read(&path).unwrap().0, None);
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            s.new_tab(w, cx);
            s.request_close(0, w, cx);
            assert!(s.tabs[0].pending_close.is_some());
            s.tabs[1].editor.update(cx, |e, cx| {
                e.replace_and_mark_text_in_range(None, "wen", Some(3..3), w, cx)
            });
        });
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(app.window.into(), |_, w, cx| {
        let s = app.view.read(cx);
        assert_eq!(s.tabs.len(), 2);
        assert!(s.tabs[0].pending_close.is_none() && s.composing(cx));
        let editor = s.tabs[1].editor.clone();
        assert!(editor.focus_handle(cx).is_focused(w));
        editor.update(cx, |e, cx| e.replace_text_in_range(None, "文", w, cx));
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(app.text(cx), "文");
    cx.update(|cx| assert_eq!(app.view.read(cx).tabs.len(), 2));
}

#[gpui_kit::test]
fn pending_batch_close_skips_a_new_pin_and_continues_by_id(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("first.txt");
    fs::write(&path, "keep").unwrap();
    let app = Fixture::with_tab(cx, storage::read(&path).unwrap().0, None);
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            s.new_tab(w, cx);
            let id = s.tabs[0].id;
            s.close_many(vec![id, s.tabs[1].id], w, cx);
            assert!(s.tabs[0].pending_close.is_some());
            s.pin(id, cx);
        });
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(app.text(cx), "keep");
    cx.update(|cx| {
        let s = app.view.read(cx);
        assert_eq!(s.tabs.len(), 1);
        assert!(s.tabs[0].tools.pinned && s.tabs[0].pending_close.is_none());
    });
}

#[gpui_kit::test]
fn reopening_the_same_file_supersedes_a_pending_close(cx: &mut TestAppContext) {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().canonicalize().unwrap().join("keep.txt");
    fs::write(&path, "keep").unwrap();
    for recent in [true, false] {
        let app = Fixture::with_tab(cx, storage::read(&path).unwrap().0, None);
        let id = cx
            .update_window(app.window.into(), |_, w, cx| {
                app.view.update(cx, |s, cx| {
                    let id = s.tabs[0].id;
                    s.request_close(0, w, cx);
                    assert!(s.tabs[0].pending_close.is_some());
                    if recent {
                        s.open_recent(path.clone(), w, cx);
                    } else {
                        // Deliver a checked batch before the close worker replies.
                        let batch = crate::files::CheckedOpen::prepare(
                            crate::files::Opened::batch(vec![path.clone()], &[]),
                            std::slice::from_ref(&path),
                            &s.store,
                        );
                        s.accept_files(batch, None, w, cx);
                    }
                    assert!(s.tabs[0].pending_close.is_none());
                    id
                })
            })
            .unwrap();
        cx.run_until_parked();
        assert_eq!(app.text(cx), "keep");
        cx.update(|cx| assert_eq!(app.view.read(cx).tabs[0].id, id));
    }
}

#[gpui_kit::test]
fn save_and_explicit_reload_supersede_pending_close(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("open.txt");
    fs::write(&path, "keep").unwrap();
    for reload in [false, true] {
        let app = Fixture::with_tab(cx, storage::read(&path).unwrap().0, None);
        cx.update_window(app.window.into(), |_, w, cx| {
            app.view.update(cx, |s, cx| {
                s.request_close(0, w, cx);
                assert!(s.tabs[0].pending_close.is_some());
                if reload {
                    s.reload(None, w, cx);
                } else {
                    s.save(0, false, false, w, cx);
                }
                assert!(s.tabs[0].pending_close.is_none());
            });
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(app.text(cx), "keep");
    }
}

#[gpui_kit::test]
fn single_close_supersedes_an_earlier_batch_for_the_same_tab(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("first.txt");
    fs::write(&path, "first").unwrap();
    let app = Fixture::with_tab(cx, storage::read(&path).unwrap().0, None);
    let other = cx
        .update_window(app.window.into(), |_, w, cx| {
            app.view.update(cx, |s, cx| {
                s.new_tab(w, cx);
                let other = s.tabs[1].id;
                s.close_many(vec![s.tabs[0].id, other], w, cx);
                s.request_close(0, w, cx);
                other
            })
        })
        .unwrap();
    cx.run_until_parked();
    cx.update(|cx| {
        let s = app.view.read(cx);
        assert_eq!(s.tabs.len(), 1);
        assert_eq!(s.tabs[0].id, other);
    });
}

#[gpui_kit::test]
fn batch_close_stops_when_another_editor_starts_composing_during_save(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("first.txt");
    fs::write(&path, "before").unwrap();
    let app = Fixture::with_tab(cx, storage::read(&path).unwrap().0, Some("saved".into()));
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            s.layout.locale = "zh-CN".into();
            s.new_tab(w, cx);
            // Start just after answering Yes for the first tab.
            let rest = Batch::Close([s.tabs[1].id].into());
            s.save_next(0, false, true, Some(rest), w, cx);
            assert!(s.tabs[0].saving);
            s.tabs[1].editor.update(cx, |e, cx| {
                e.replace_and_mark_text_in_range(None, "wen", Some(3..3), w, cx)
            });
        });
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(fs::read(&path).unwrap(), b"saved");
    cx.update_window(app.window.into(), |_, w, cx| {
        let s = app.view.read(cx);
        assert!(!s.tabs[0].dirty && !s.tabs[0].saving && s.pending_save.is_none());
        assert_eq!(s.layout.active, 1);
        assert!(s.composing(cx) && !s.native_dialog);
        let notice = s.notice.as_deref().unwrap();
        assert!(notice.contains("停止关闭标签") && notice.contains("输入法"));
        let editor = s.tabs[1].editor.clone();
        assert!(editor.focus_handle(cx).is_focused(w));
        editor.update(cx, |e, cx| e.replace_text_in_range(None, "文", w, cx));
    })
    .unwrap();
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(1));
    cx.run_until_parked();
    assert_eq!(app.text(cx), "文");
    cx.update(|cx| assert_eq!(app.view.read(cx).tabs.len(), 2));
}

#[gpui_kit::test]
fn close_during_save_as_ignores_the_path_and_warns_if_ime_started(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("untitled.txt");
    let app = Fixture::new(cx, "draft");
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            s.layout.locale = "en-US".into();
            s.save(0, false, true, w, cx);
            assert!(s.native_dialog);
            s.tabs[0].editor.update(cx, |e, cx| {
                e.replace_and_mark_text_in_range(None, "wen", Some(3..3), w, cx)
            });
        });
    })
    .unwrap();
    cx.simulate_new_path_selection(|_| Some(path.clone()));
    cx.run_until_parked();
    assert!(!path.exists());
    cx.update(|cx| {
        let s = app.view.read(cx);
        assert!(s.composing(cx) && !s.native_dialog && s.pending_save.is_none());
        assert!(s.tabs[0].dirty && s.tabs[0].doc.path.is_none());
        assert!(s.notice.as_deref().unwrap().contains("composition"));
    });
}

#[gpui_kit::test]
fn batch_close_stops_if_a_dialog_opens_during_save(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("first.txt");
    fs::write(&path, "before").unwrap();
    let app = Fixture::with_tab(cx, storage::read(&path).unwrap().0, Some("saved".into()));
    let (send, receive) = async_channel::bounded(1);
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            s.layout.locale = "en-US".into();
            s.new_tab(w, cx);
            let rest = Batch::Close([s.tabs[1].id].into());
            s.save_next(0, false, true, Some(rest), w, cx);
            s.show_dialog(
                w,
                cx,
                async move { receive.recv().await.unwrap() },
                |_, (), _, _| {},
            );
        });
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(fs::read(&path).unwrap(), b"saved");
    cx.update(|cx| {
        let s = app.view.read(cx);
        assert!(s.native_dialog && !s.tabs[0].dirty && !s.tabs[0].saving);
        let notice = s.notice.as_deref().unwrap();
        assert!(notice.contains("Stopped closing tabs") && notice.contains("dialog"));
    });
    send.try_send(()).unwrap();
    cx.run_until_parked();
    cx.update(|cx| assert_eq!(app.view.read(cx).tabs.len(), 2));
}
