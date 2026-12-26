use super::{MAX_LINES, compute};

#[test]
fn block_ranges_restore_empty_unicode_and_final_newline_exactly() {
    for (old, new) in [
        ("", "新\n"),
        ("A\n", ""),
        ("A\nB\n", "A\n"),
        ("α\nβ", "α\nβ\n"),
        ("one\n two\n  three", "one\ntwo\nthree"),
        ("ab\ncd\nef\ngh\n", "a\ncd\nef\n尾\n"),
        ("🌸\n开\n花\n", "花\n"),
        ("💻💻", "💻"),
        ("", ""),
    ] {
        let mut buf = new.to_owned();
        let hunks = compute(old, new).unwrap();
        for h in hunks.iter().rev() {
            assert!(h.rows.start < h.rows.end && h.rows.end <= new.split('\n').count());
            buf.replace_range(h.now.clone(), &old[h.before.clone()]);
        }
        assert_eq!(buf, old);
    }
    assert_eq!(compute("x\n末\n", "x\n").unwrap()[0].rows, 1..2);
    assert!(compute("x", &"\n".repeat(MAX_LINES)).is_none());
    assert!(compute("x", &"a".repeat(crate::LARGE)).is_none());
}

#[cfg(feature = "ui-tests")]
mod ui {
    use crate::{storage, ui_tests::Fixture};
    use gpui_kit::{AppContext, TestAppContext, test::TestWindowExt};
    use std::{fs, time::Duration};

    fn settle(app: &Fixture, cx: &mut TestAppContext) {
        app.render(cx);
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_millis(400));
        cx.run_until_parked();
        app.render(cx);
    }

    #[gpui_kit::test]
    fn revert_one_block_is_undoable_across_tabs_and_does_not_write(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("edit.txt");
        fs::write(&path, "甲\nmiddle\n乙").unwrap();
        let (doc, _) = storage::read(&path).unwrap();
        let app = Fixture::with_tab(cx, doc, None);
        app.shortcut(cx, "a");
        app.input(cx, "一\nmiddle\n二");
        settle(&app, cx);
        app.key(cx, "f7");
        app.key(cx, "shift-f7");
        let selected = cx.update(|cx| {
            let t = &app.view.read(cx).tabs[0];
            assert_eq!(t.changes.hunks.len(), 2);
            t.changes.selected.unwrap()
        });
        cx.update_window(app.window.into(), |_, w, cx| w.click("revert-change", cx))
            .unwrap();
        settle(&app, cx);
        assert_eq!(
            app.text(cx),
            if selected == 0 {
                "甲\nmiddle\n二"
            } else {
                "一\nmiddle\n乙"
            }
        );
        app.shortcut(cx, "n");
        app.input(cx, "other");
        app.shortcut(cx, "p");
        app.key(cx, "up");
        app.key(cx, "enter");
        app.shortcut(cx, "z");
        assert_eq!(app.text(cx), "一\nmiddle\n二");
        assert_eq!(fs::read_to_string(path).unwrap(), "甲\nmiddle\n乙");
    }

    #[gpui_kit::test]
    fn stale_block_is_ignored_after_more_input(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("edit.txt");
        fs::write(&path, "base").unwrap();
        let (doc, _) = storage::read(&path).unwrap();
        let app = Fixture::with_tab(cx, doc, None);
        app.input(cx, "first");
        settle(&app, cx);
        app.key(cx, "f7");
        let key = cx.update(|cx| {
            let t = &app.view.read(cx).tabs[0];
            (t.id, t.revision, t.changes.selected.unwrap())
        });
        app.input(cx, "second");
        let expected = app.text(cx);
        cx.update_window(app.window.into(), |_, w, cx| {
            app.view
                .update(cx, |s, cx| s.apply_change(key, false, w, cx))
        })
        .unwrap();
        assert_eq!(app.text(cx), expected);
    }
}
