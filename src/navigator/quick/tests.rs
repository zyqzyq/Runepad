use super::split_at_line;

#[test]
fn parse_position_keeps_drive_letters_and_handles_overflow() {
    assert_eq!(
        split_at_line(r"C:\源码\file.rs:13:2"),
        (r"C:\源码\file.rs", Some((13, 2)))
    );
    assert_eq!(split_at_line(":18"), ("", Some((18, 1))));
    for item in ["name:0", "x:", "x:18446744073709551616", r"C:\tmp"] {
        assert_eq!(split_at_line(item), (item, None));
    }
}

#[cfg(feature = "ui-tests")]
mod ui {
    use crate::{Document, Layout, ui_tests::Fixture};
    use gpui_kit::{AppContext, EntityInputHandler, Focusable, TestAppContext};
    use std::{fs, time::Duration};

    fn settle(app: &Fixture, cx: &mut TestAppContext) {
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_millis(200));
        cx.run_until_parked();
        app.render(cx);
    }

    #[gpui_kit::test]
    fn quick_open_folder_and_jump_without_duplicate_tabs(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let nested = root.join("deep");
        fs::create_dir_all(&nested).unwrap();
        fs::write(nested.join("hello.txt"), "a\n中🌟b").unwrap();
        let app = Fixture::restore(
            cx,
            Layout {
                root: Some(root),
                ..Layout::default()
            },
            Document::default(),
            Some("scratch".into()),
        );
        app.shortcut(cx, "p");
        app.input(cx, "hello:2:4");
        settle(&app, cx);
        app.key(cx, "enter");
        settle(&app, cx);
        assert_eq!(app.text(cx), "a\n中🌟b");
        assert_eq!(app.selections(cx), vec![9..9]);
        app.shortcut(cx, "p");
        app.input(cx, "hello:2");
        settle(&app, cx);
        cx.update(|cx| {
            let s = app.view.read(cx);
            let n = s.navigator.as_ref().unwrap();
            assert!(n.quick.rows.is_empty());
            assert_eq!(n.results.len(), 1);
        });
        app.key(cx, "enter");
        assert_eq!(app.selections(cx), vec![2..2]);
        cx.update(|cx| assert_eq!(app.view.read(cx).tabs.len(), 2));
    }

    #[gpui_kit::test]
    fn quick_outline_line_and_command_palette_preserve_undo(cx: &mut TestAppContext) {
        let app = Fixture::new(cx, "## Intro\nx\nfn index() {}\nlast");
        app.shortcut(cx, "p");
        app.input(cx, ":2");
        app.key(cx, "enter");
        assert_eq!(app.selections(cx), vec![9..9]);
        app.shortcut(cx, "p");
        app.input(cx, "@index");
        settle(&app, cx);
        app.key(cx, "enter");
        assert_eq!(app.selections(cx), vec![11..11]);
        app.shortcut(cx, "shift-p");
        app.input(cx, "Reverse Lines");
        app.key(cx, "enter");
        settle(&app, cx);
        assert_eq!(app.text(cx), "last\nfn index() {}\nx\n## Intro");
        app.shortcut(cx, "z");
        assert_eq!(app.text(cx), "## Intro\nx\nfn index() {}\nlast");
    }

    #[gpui_kit::test]
    fn latest_file_jump_wins_even_if_previous_read_finishes_late(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let first = root.join("first.txt");
        let second = root.join("second.txt");
        fs::write(&first, "first").unwrap();
        fs::write(&second, "second\nx").unwrap();
        let app = Fixture::new(cx, "original");
        cx.update_window(app.window.into(), |_, w, cx| {
            app.view.update(cx, |s, cx| {
                s.open_quick_path(first, Some((1, 2)), w, cx);
                s.open_quick_path(second, Some((2, 1)), w, cx);
            })
        })
        .unwrap();
        settle(&app, cx);
        assert_eq!(app.text(cx), "second\nx");
        assert_eq!(app.selections(cx), vec![7..7]);
    }

    #[gpui_kit::test]
    fn picker_keeps_committed_results_during_preedit(cx: &mut TestAppContext) {
        let app = Fixture::new(cx, "# title");
        app.shortcut(cx, "p");
        app.input(cx, "@title");
        let field = cx.update(|cx| app.view.read(cx).navigator.as_ref().unwrap().input.clone());
        cx.update_window(app.window.into(), |_, w, cx| {
            field.update(cx, |s, cx| {
                s.replace_and_mark_text_in_range(None, "pin", Some(3..3), w, cx)
            })
        })
        .unwrap();
        settle(&app, cx);
        cx.update_window(app.window.into(), |_, w, cx| {
            let nav = app.view.read(cx).navigator.as_ref().unwrap();
            assert!(nav.composing(cx));
            assert!(!nav.quick.pending);
            assert_eq!(nav.quick.rows.len(), 1);
            assert!(field.focus_handle(cx).is_focused(w));
            field.update(cx, |q, cx| q.replace_text_in_range(None, "", w, cx));
        })
        .unwrap();
        app.key(cx, "escape");
        assert_eq!(app.text(cx), "# title");
    }

    #[gpui_kit::test]
    fn stale_picker_does_not_replace_new_query(cx: &mut TestAppContext) {
        let app = Fixture::new(cx, "# title\nx");
        app.shortcut(cx, "p");
        app.input(cx, "@title");
        app.key(cx, "escape");
        app.shortcut(cx, "p");
        app.input(cx, ":2");
        settle(&app, cx);
        app.key(cx, "enter");
        assert_eq!(app.selections(cx), vec![8..8]);
    }
}
