use super::{Content, Kind, pages};
use crate::ui_tests::Fixture;
use gpui_kit::{AppContext, TestAppContext, px, size, test::TestWindowExt};
use std::{fs, time::Duration};

#[gpui_kit::test]
fn compares_buffers_without_replacing_them_or_their_undo_history(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, "alpha\n");
    app.shortcut(cx, "n");
    app.input(cx, "beta");
    app.key(cx, "enter");
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            let other = s.tabs[0].id;
            s.show_preview(Kind::Tabs, w, cx);
            s.compare_tab(other, cx);
        })
    })
    .unwrap();
    cx.run_until_parked();
    app.render(cx);
    cx.update_window(app.window.into(), |_, w, cx| {
        let state = app.view.read(cx);
        let Some(Content::Diff(diff)) = &state.previewer.content else {
            panic!("diff did not load");
        };
        assert_eq!(diff.model.old, "alpha\n");
        assert_eq!(diff.model.new, "beta\n");
        assert_eq!(state.tabs.len(), 2);
        assert!(w.try_find("preview-pane").is_some());
        w.click("preview-close", cx);
    })
    .unwrap();
    app.render(cx);
    assert_eq!(app.text(cx), "beta\n");
    app.shortcut(cx, "z");
    assert_eq!(app.text(cx), "beta");
    app.shortcut(cx, "z");
    assert_eq!(app.text(cx), "");
}

#[gpui_kit::test]
fn markdown_preview_tracks_active_revisions_and_does_not_enter_snapshots(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, "# one");
    cx.simulate_window_resize(app.window.into(), size(px(400.), px(300.)));
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view
            .update(cx, |s, cx| s.show_preview(Kind::Markdown, w, cx))
    })
    .unwrap();
    app.render(cx);
    app.input(cx, "new ");
    cx.executor().advance_clock(Duration::from_millis(250));
    cx.run_until_parked();
    app.render(cx);
    cx.update_window(app.window.into(), |_, w, cx| {
        let state = app.view.read(cx);
        let Some(Content::Markdown {
            text: Some(text), ..
        }) = &state.previewer.content
        else {
            panic!("preview missing");
        };
        assert_eq!(text.as_ref(), "new # one");
        assert_eq!(state.snapshot(cx).tabs.len(), 1);
        assert!(w.find("preview-pane").bounds().size.width <= px(160.));
    })
    .unwrap();
}

#[gpui_kit::test]
fn paused_follow_preserves_last_view_until_resume_then_closes(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, "editing");
    let path = app._home.path().join("growing.log");
    fs::write(&path, "first\n").unwrap();
    cx.update(|cx| {
        app.view.update(cx, |s, cx| {
            s.browse_file(path.clone(), pages::Location::End, true, cx)
        })
    });
    cx.run_until_parked();
    app.render(cx);
    cx.update(|cx| app.view.update(cx, |s, _| s.previewer.pause(true)));
    fs::write(&path, "first\nsecond\n").unwrap();
    cx.executor().advance_clock(Duration::from_millis(900));
    cx.run_until_parked();
    app.render(cx);
    cx.update(|cx| {
        app.view.update(cx, |s, _| {
            let Some(Content::Browser(b)) = &s.previewer.content else {
                panic!("missing log");
            };
            assert_eq!(b.page.as_ref().unwrap().text, "first\n");
            assert_eq!(b.pending.as_ref().unwrap().text, "first\nsecond\n");
            s.previewer.pause(false);
            let Some(Content::Browser(b)) = &s.previewer.content else {
                panic!("missing log");
            };
            assert_eq!(b.page.as_ref().unwrap().text, "first\nsecond\n");
            assert!(b.pending.is_none());
            s.previewer.reset(None);
        })
    });
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    cx.update(|cx| assert!(!app.view.read(cx).previewer.is_open()));
    assert_eq!(app.text(cx), "editing");
}

#[gpui_kit::test]
fn preview_switching_drops_obsolete_work_and_preserves_editor_width(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, "current");
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            s.show_preview(Kind::Markdown, w, cx);
            s.compare_history("snapshot".into(), "old".into(), w, cx);
        })
    })
    .unwrap();
    cx.executor().advance_clock(Duration::from_millis(300));
    cx.run_until_parked();
    for width in [400., 640., 1100., 1800.] {
        cx.simulate_window_resize(app.window.into(), size(px(width), px(500.)));
        app.render(cx);
        cx.update_window(app.window.into(), |_, w, cx| {
            let s = app.view.read(cx);
            let Some(Content::Diff(diff)) = &s.previewer.content else {
                panic!("stale panel")
            };
            assert_eq!(diff.model.old, "old");
            assert_eq!(diff.model.new, "current");
            let panel = w.find("preview-pane").bounds();
            assert!(panel.left() >= px(249.), "{width}: {panel:?}");
            assert!(panel.right() <= px(width + 1.), "{width}: {panel:?}");
            assert!(panel.contains(&w.find("preview-close").bounds().center()));
        })
        .unwrap();
    }
    assert_eq!(app.text(cx), "current");
}

#[gpui_kit::test]
fn log_wheel_pauses_and_resuming_follows_without_focusing_the_editor(cx: &mut TestAppContext) {
    use gpui_kit::{InputEvent, ScrollDelta, ScrollEvent, point};
    let app = Fixture::new(cx, "draft");
    let path = app._home.path().join("moving.log");
    fs::write(&path, "INFO example\n".repeat(1000)).unwrap();
    cx.update(|cx| {
        app.view.update(cx, |s, cx| {
            s.browse_file(path, pages::Location::End, true, cx)
        })
    });
    cx.run_until_parked();
    app.render(cx);
    app.render(cx);
    cx.update_window(app.window.into(), |_, w, cx| {
        let center = app
            .view
            .read(cx)
            .previewer
            .scroll
            .0
            .borrow()
            .base_handle
            .bounds()
            .center();
        w.dispatch_event(
            ScrollEvent {
                position: center,
                delta: ScrollDelta::Lines(point(0., 3.)),
                ..Default::default()
            }
            .to_platform_input(),
            cx,
        );
    })
    .unwrap();
    app.render(cx);
    cx.update_window(app.window.into(), |_, w, cx| {
        let Some(Content::Browser(b)) = &app.view.read(cx).previewer.content else {
            panic!("missing log");
        };
        assert!(b.paused);
        w.click("follow", cx);
    })
    .unwrap();
    app.render(cx);
    cx.update(|cx| {
        app.view.update(cx, |s, _| {
            let Some(Content::Browser(b)) = &s.previewer.content else {
                panic!("missing log");
            };
            assert!(!b.paused);
            s.previewer.reset(None);
        })
    });
    assert_eq!(app.text(cx), "draft");
}
