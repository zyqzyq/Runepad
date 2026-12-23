use super::*;
use crate::files::Batch;
use gpui_kit::{EntityInputHandler, Focusable};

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
