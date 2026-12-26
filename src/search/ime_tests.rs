//! Exercise the editor and search panel together. These callbacks simulate
//! platform composition messages, not an operating-system candidate popup.
use crate::ui_tests::Fixture;
use gpui_kit::{AppContext, EntityInputHandler, Focusable, TestAppContext, test::TestWindowExt};

fn mark_editor(app: &Fixture, cx: &mut TestAppContext) {
    cx.update_window(app.window.into(), |_, w, cx| {
        let editor = app.view.read(cx).tabs[0].editor.clone();
        editor.update(cx, |state, cx| {
            state.replace_and_mark_text_in_range(None, "zhong", Some(5..5), w, cx);
        });
    })
    .unwrap();
    app.render(cx);
}

#[gpui_kit::test]
fn editor_preedit_survives_candidate_keys_and_undo_until_commit(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, "稿");
    app.input(cx, "前");
    mark_editor(&app, cx);
    for key in ["enter", "escape", "backspace", "delete", "tab", "shift-tab"] {
        app.key(cx, key);
        assert_eq!(app.text(cx), "前zhong稿", "{key}");
        cx.update(|cx| assert!(app.view.read(cx).composing(cx), "{key}"));
    }
    for key in ["z", "shift-z", "f", "r", "alt-g", "n", "s"] {
        app.shortcut(cx, key);
        assert_eq!(app.text(cx), "前zhong稿", "{key}");
        cx.update(|cx| assert!(app.view.read(cx).composing(cx), "{key}"));
    }
    cx.update_window(app.window.into(), |_, w, cx| {
        let s = app.view.read(cx);
        assert_eq!(s.tabs.len(), 1);
        assert!(s.tabs[0].search.is_none());
        let editor = s.tabs[0].editor.clone();
        assert!(editor.focus_handle(cx).is_focused(w));
        editor.update(cx, |state, cx| {
            state.replace_text_in_range(None, "中", w, cx)
        });
    })
    .unwrap();
    app.shortcut(cx, "z");
    assert_eq!(app.text(cx), "前稿");
    app.shortcut(cx, "shift-z");
    assert_eq!(app.text(cx), "前中稿");
}

#[gpui_kit::test]
fn candidate_digits_and_space_do_not_replace_the_marked_range(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, "稿");
    mark_editor(&app, cx);
    for key in ["space", "1", "9", "0"] {
        app.key(cx, key);
        assert_eq!(app.text(cx), "zhong稿", "{key}");
        cx.update(|cx| assert!(app.view.read(cx).composing(cx)));
    }
    cx.update_window(app.window.into(), |_, w, cx| {
        let editor = app.view.read(cx).tabs[0].editor.clone();
        editor.update(cx, |s, cx| s.replace_text_in_range(None, "中", w, cx));
    })
    .unwrap();
    app.key(cx, "space 1");
    assert_eq!(app.text(cx), "中 1稿");
}

#[gpui_kit::test]
fn empty_composition_callbacks_release_the_save_and_exit_guards(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("测试.txt");
    std::fs::write(&file, "稿").unwrap();
    let doc = crate::storage::read(&file).unwrap().0;
    let app = Fixture::with_tab(cx, doc, None);
    app.input(cx, "前");
    for empty_mark in [true, false] {
        mark_editor(&app, cx);
        app.shortcut(cx, "s");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "稿");
        cx.update(|cx| assert!(!app.view.update(cx, |s, cx| s.flush(cx))));
        cancel_editor(&app, cx, empty_mark);
        cx.update(|cx| {
            app.view.update(cx, |s, cx| {
                assert!(!s.composing(cx));
                assert!(s.flush(cx));
                let saved = s.store.load().unwrap();
                assert_eq!(saved.tabs[0].draft.as_deref(), Some("前稿"));
            });
        });
        assert_eq!(app.text(cx), "前稿");
    }
    mark_editor(&app, cx);
    cx.update_window(app.window.into(), |_, w, cx| {
        let editor = app.view.read(cx).tabs[0].editor.clone();
        editor.update(cx, |state, cx| {
            state.replace_text_in_range(None, "中", w, cx);
            state.replace_and_mark_text_in_range(None, "", None, w, cx);
            assert!(!state.is_composing());
        });
    })
    .unwrap();
    app.shortcut(cx, "s");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "前中稿");
    app.shortcut(cx, "z");
    assert_eq!(app.text(cx), "前稿");
}

#[gpui_kit::test]
fn cancelling_preedit_over_a_selection_does_not_leave_untracked_edits(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("selected.txt");
    std::fs::write(&file, "原文").unwrap();
    for empty_mark in [true, false] {
        let app = Fixture::with_tab(cx, crate::storage::read(&file).unwrap().0, None);
        app.shortcut(cx, "a");
        mark_editor(&app, cx);
        cancel_editor(&app, cx, empty_mark);
        // The next UI event can be a window close, without a redraw or timer.
        cx.update(|cx| {
            app.view.update(cx, |s, cx| {
                assert!(!s.composing(cx));
                assert!(s.tabs[0].dirty);
                assert_eq!(s.tabs[0].revision, 1);
                assert!(s.flush(cx));
                let saved = s.store.load().unwrap();
                assert_eq!(saved.tabs[0].draft.as_deref(), Some(""));
            })
        });
        app.shortcut(cx, "z");
        assert_eq!(app.text(cx), "原文");
        assert_eq!(app.selections(cx), vec![0..6]);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "原文");
    }
}

fn cancel_editor(app: &Fixture, cx: &mut TestAppContext, empty_mark: bool) {
    cx.update_window(app.window.into(), |_, w, cx| {
        let editor = app.view.read(cx).tabs[0].editor.clone();
        editor.update(cx, |s, cx| {
            // Windows maps empty GCS_COMPSTR to the marked-text callback and
            // WM_IME_COMPOSITION with lParam zero to the normal text callback.
            if empty_mark {
                s.replace_and_mark_text_in_range(None, "", None, w, cx);
            } else {
                s.replace_text_in_range(None, "", w, cx);
            }
            assert!(s.marked_text_range(w, cx).is_none());
        });
    })
    .unwrap();
}

#[gpui_kit::test]
fn cancelling_at_a_caret_does_not_consume_the_previous_undo(cx: &mut TestAppContext) {
    for empty_mark in [true, false] {
        let app = Fixture::new(cx, "原文");
        app.input(cx, "新增");
        mark_editor(&app, cx);
        cancel_editor(&app, cx, empty_mark);
        assert_eq!(app.text(cx), "新增原文");
        app.shortcut(cx, "z");
        assert_eq!(app.text(cx), "原文");
    }
}

#[gpui_kit::test]
fn search_preedit_keeps_its_field_and_prevents_focus_transfer(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, "中文 同文");
    app.shortcut(cx, "f");
    app.key(cx, "tab");
    cx.update_window(app.window.into(), |_, w, cx| {
        w.click("rx-query", cx);
    })
    .unwrap();
    let query = cx.update(|cx| {
        app.view.read(cx).tabs[0]
            .search
            .as_ref()
            .unwrap()
            .query
            .clone()
    });
    cx.update_window(app.window.into(), |_, w, cx| {
        query.update(cx, |q, cx| {
            q.replace_and_mark_text_in_range(None, "wen", Some(3..3), w, cx);
        });
    })
    .unwrap();
    app.render(cx);
    for key in [
        "tab",
        "shift-tab",
        "enter",
        "escape",
        "alt-down",
        if cfg!(target_os = "macos") {
            "cmd-enter"
        } else {
            "ctrl-enter"
        },
        if cfg!(target_os = "macos") {
            "cmd-shift-space"
        } else {
            "ctrl-shift-space"
        },
        "ctrl-tab",
        "space",
        "2",
    ] {
        app.key(cx, key);
        cx.update_window(app.window.into(), |_, w, cx| {
            assert!(query.read(cx).is_composing(), "{key}");
            assert!(query.focus_handle(cx).is_focused(w), "{key}");
            assert!(w.try_find("rx-history-close").is_none(), "{key}");
            assert_eq!(query.read(cx).value().as_ref(), "wen");
        })
        .unwrap();
    }
    cx.update_window(app.window.into(), |_, w, cx| {
        w.click("rx-replacement", cx);
        assert!(query.focus_handle(cx).is_focused(w));
        query.update(cx, |q, cx| q.replace_text_in_range(None, "文", w, cx));
    })
    .unwrap();
    app.key(cx, "enter");
    cx.run_until_parked();
    assert_eq!(app.selections(cx), vec![3..6]);
    app.key(cx, "escape");
    assert_eq!(app.text(cx), "中文 同文");
}

#[gpui_kit::test]
fn replacing_waits_for_the_ime_and_is_undoable_after_commit(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, "a a");
    app.shortcut(cx, "f");
    app.input(cx, "a");
    app.key(cx, "enter");
    cx.run_until_parked();
    app.key(cx, "tab");
    let replace = cx.update(|cx| {
        app.view.read(cx).tabs[0]
            .search
            .as_ref()
            .unwrap()
            .replacement
            .clone()
    });
    cx.update_window(app.window.into(), |_, w, cx| {
        replace.update(cx, |q, cx| {
            q.replace_and_mark_text_in_range(None, "zi", Some(2..2), w, cx);
        });
    })
    .unwrap();
    app.render(cx);
    app.key(cx, "enter");
    app.shortcut(cx, "z");
    app.shortcut(cx, "f");
    cx.update_window(app.window.into(), |_, w, cx| {
        w.click("rx-query", cx);
        assert!(replace.read(cx).is_composing());
        assert!(replace.focus_handle(cx).is_focused(w));
        replace.update(cx, |q, cx| q.replace_text_in_range(None, "字", w, cx));
    })
    .unwrap();
    assert_eq!(app.text(cx), "a a");
    app.key(cx, "enter");
    cx.run_until_parked();
    assert_eq!(app.text(cx), "字 a");
    app.key(cx, "escape");
    app.shortcut(cx, "z");
    assert_eq!(app.text(cx), "a a");
}

#[gpui_kit::test]
fn query_preedit_clears_stale_preview_and_restarts_it_after_cancel(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, "a a");
    app.shortcut(cx, "f");
    app.input(cx, "a");
    let query = cx.update(|cx| {
        app.view.read(cx).tabs[0]
            .search
            .as_ref()
            .unwrap()
            .query
            .clone()
    });
    let count = |cx: &mut TestAppContext| {
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(100));
        cx.run_until_parked();
        cx.update(|cx| {
            app.view.read(cx).tabs[0]
                .search
                .as_ref()
                .unwrap()
                .preview_ranges(cx)
                .len()
        })
    };
    assert_eq!(count(cx), 2);
    for selected in [false, true] {
        if selected {
            app.shortcut(cx, "a");
        }
        cx.update_window(app.window.into(), |_, w, cx| {
            query.update(cx, |s, cx| {
                s.replace_and_mark_text_in_range(None, "zi", None, w, cx)
            });
        })
        .unwrap();
        assert_eq!(count(cx), 0);
        cx.update_window(app.window.into(), |_, w, cx| {
            query.update(cx, |s, cx| {
                s.replace_and_mark_text_in_range(None, "", None, w, cx)
            });
        })
        .unwrap();
        assert_eq!(count(cx), if selected { 0 } else { 2 });
    }
}
