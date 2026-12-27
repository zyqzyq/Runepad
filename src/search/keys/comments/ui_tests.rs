use crate::{Document, ui_tests::Fixture};
use gpui_kit::{AppContext, EntityInputHandler, Focusable, TestAppContext};

fn sql(cx: &mut TestAppContext, body: &str) -> Fixture {
    Fixture::with_tab(
        cx,
        Document {
            path: Some("notes.sql".into()),
            ..Default::default()
        },
        Some(body.to_owned()),
    )
}

#[gpui_kit::test]
fn comment_shortcut_keeps_find_focus_for_small_and_large_edits(cx: &mut TestAppContext) {
    for bytes in [12, super::FOREGROUND + 1] {
        let body = "a".repeat(bytes);
        let app = sql(cx, &body);
        app.shortcut(cx, "f");
        let focus = cx
            .update_window(app.window.into(), |_, w, cx| {
                let panel = app.view.read(cx).tabs[0].search.as_ref().unwrap();
                let focus = panel.query.focus_handle(cx);
                assert!(focus.is_focused(w));
                focus
            })
            .unwrap();
        app.shortcut(cx, "/");
        assert_eq!(app.text(cx), format!("-- {body}"));
        cx.update_window(app.window.into(), |_, w, _| assert!(focus.is_focused(w)))
            .unwrap();
    }
}

#[gpui_kit::test]
fn latest_comment_or_occurrence_command_wins_before_either_completes(cx: &mut TestAppContext) {
    let body = format!("word word {}", "x".repeat(super::FOREGROUND));
    for comment_last in [false, true] {
        let app = sql(cx, &body);
        cx.update_window(app.window.into(), |_, w, cx| {
            app.view.update(cx, |s, cx| {
                s.tabs[0]
                    .editor
                    .update(cx, |e, cx| e.set_selected_range(0..4, cx));
                if comment_last {
                    s.occurrences(false, w, cx);
                    s.occurrences(true, w, cx);
                    s.comment(w, cx);
                } else {
                    s.comment(w, cx);
                    s.occurrences(false, w, cx);
                }
                let commands = &s.tabs[0].commands;
                assert_eq!(commands.comments.is_some(), comment_last);
                assert_eq!(commands.occurrences.is_some(), !comment_last);
            });
        })
        .unwrap();
        cx.run_until_parked();
        if comment_last {
            assert_eq!(app.text(cx), format!("-- {body}"));
            assert_eq!(app.selections(cx), vec![3..7]);
        } else {
            assert_eq!(app.text(cx), body);
            assert_eq!(app.selections(cx), [5..9, 0..4]);
        }
    }
}

#[gpui_kit::test]
fn large_line_comments_keep_bookmarks_direction_and_one_undo(cx: &mut TestAppContext) {
    let line = "  中文🙂\n";
    let body = line.repeat(5200);
    let app = sql(cx, &body);
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            let editor = s.tabs[0].editor.clone();
            editor.update(cx, |e, cx| e.set_selected_range(line.len()..line.len(), cx));
            s.toggle_bookmark(cx);
            editor.update(cx, |e, cx| {
                e.set_selected_range_with_direction(0..body.len(), true, cx);
            });
            s.comment(w, cx);
            assert!(s.tabs[0].commands.comments.is_some());
            assert_eq!(editor.read(cx).text().len(), body.len());
        });
    })
    .unwrap();
    cx.run_until_parked();
    let marked = "  -- 中文🙂\n".repeat(5200);
    assert_eq!(app.text(cx), marked);
    cx.update(|cx| {
        let s = app.view.read(cx);
        let tab = &s.tabs[0];
        assert!(tab.commands.comments.is_none());
        assert_eq!(tab.tools.bookmark_rows(), [1]);
        assert_eq!(tab.editor.read(cx).selections(), [(0..marked.len(), true)]);
    });
    app.shortcut(cx, "/");
    assert_eq!(app.text(cx), body);
    app.shortcut(cx, "z");
    assert_eq!(app.text(cx), marked);
    app.shortcut(cx, "z");
    assert_eq!(app.text(cx), body);
    cx.update(|cx| assert_eq!(app.view.read(cx).tabs[0].tools.bookmark_rows(), [1]));
}

#[gpui_kit::test]
fn explicit_block_comments_roundtrip_near_and_distant_carets(cx: &mut TestAppContext) {
    for gap in ["🙂".to_owned(), "中🙂\n".repeat(8300)] {
        let body = format!("左{gap}右");
        let app = sql(cx, &body);
        let left = "左".len();
        let right = left + gap.len();
        // Keep the later caret primary, even though edits run in source order.
        cx.update(|cx| {
            let editor = app.view.read(cx).tabs[0].editor.clone();
            editor.update(cx, |e, cx| {
                e.set_selections(vec![(right..right, false), (left..left, false)], cx);
            });
        });
        app.key(cx, "alt-shift-a");
        cx.run_until_parked();
        assert_eq!(app.text(cx), format!("左/*  */{gap}/*  */右"));
        assert_eq!(
            app.selections(cx),
            [right + 9..right + 9, left + 3..left + 3]
        );
        app.key(cx, "alt-shift-a");
        cx.run_until_parked();
        assert_eq!(app.text(cx), body);
        assert_eq!(app.selections(cx), [right..right, left..left]);
    }
}

#[gpui_kit::test]
fn distant_block_comments_use_the_original_gap_and_supersede_pending_edits(
    cx: &mut TestAppContext,
) {
    let gap = "\n-- keep\n".repeat(7400);
    let body = format!("中{gap}ok");
    let app = sql(cx, &body);
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            s.tabs[0].editor.update(cx, |e, cx| {
                e.set_selections(vec![(0..3, false), (body.len() - 2..body.len(), false)], cx);
            });
            s.comment(w, cx);
            s.block_comment(w, cx);
            assert!(s.tabs[0].commands.comments.is_some());
        });
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(app.text(cx), format!("/* 中 */{gap}/* ok */"));
    assert_eq!(app.selections(cx), [3..6, body.len() + 7..body.len() + 9]);
    app.shortcut(cx, "z");
    assert_eq!(app.text(cx), body);
}

#[gpui_kit::test]
fn a_caret_in_a_long_line_cancels_commenting_on_preedit(cx: &mut TestAppContext) {
    let body = "a".repeat(super::FOREGROUND + 1);
    let app = sql(cx, &body);
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            s.comment(w, cx);
            assert!(s.tabs[0].commands.comments.is_some());
            s.tabs[0].editor.update(cx, |e, cx| {
                e.replace_and_mark_text_in_range(None, "wen", Some(3..3), w, cx);
            });
        });
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(app.window.into(), |_, w, cx| {
        let s = app.view.read(cx);
        assert!(s.composing(cx) && s.tabs[0].commands.comments.is_none());
        let editor = s.tabs[0].editor.clone();
        editor.update(cx, |e, cx| e.replace_text_in_range(None, "文", w, cx));
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(app.text(cx), format!("文{body}"));
}

#[gpui_kit::test]
fn pending_comments_do_not_follow_a_tab_or_a_new_language(cx: &mut TestAppContext) {
    let body = "select 1\n".repeat(7400);
    let app = sql(cx, &body);
    for switch in [true, false] {
        cx.update_window(app.window.into(), |_, w, cx| {
            app.view.update(cx, |s, cx| {
                s.tabs[0]
                    .editor
                    .update(cx, |e, cx| e.set_selected_range(0..body.len(), cx));
                s.comment(w, cx);
                assert!(s.tabs[0].commands.comments.is_some());
                if switch {
                    s.new_tab(w, cx);
                    s.activate(0, w, cx);
                } else {
                    s.change_language(s.tabs[0].id, Some("text"), w, cx);
                }
            });
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(app.text(cx), body);
        cx.update(|cx| assert!(app.view.read(cx).tabs[0].commands.comments.is_none()));
    }
}

#[gpui_kit::test]
fn large_comment_conflicts_only_warn_for_the_current_request(cx: &mut TestAppContext) {
    let body = format!("{}*/", "select 1\n".repeat(7400));
    let app = sql(cx, &body);
    for stale in [true, false] {
        cx.update_window(app.window.into(), |_, w, cx| {
            app.view.update(cx, |s, cx| {
                s.layout.locale = "en-US".into();
                s.tabs[0]
                    .editor
                    .update(cx, |e, cx| e.set_selected_range(0..body.len(), cx));
                s.block_comment(w, cx);
                assert!(s.tabs[0].commands.comments.is_some());
                if stale {
                    s.tabs[0]
                        .editor
                        .update(cx, |e, cx| e.set_selected_range(0..0, cx));
                }
            });
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(app.text(cx), body);
        cx.update(|cx| {
            let s = app.view.read(cx);
            assert_eq!(
                s.notice
                    .as_deref()
                    .is_some_and(|v| v.contains("Conflicting comment")),
                !stale
            );
        });
    }
}
