use super::{Content, Kind, pages};
use crate::ui_tests::Fixture;
use gpui_kit::{
    AppContext, EntityInputHandler, Focusable, TestAppContext, px, size, test::TestWindowExt,
};
use std::{fs, time::Duration};

fn browser(cx: &mut TestAppContext, app: &Fixture, check: impl FnOnce(&super::Browser)) {
    cx.update(|cx| {
        let Some(Content::Browser(b)) = &app.view.read(cx).previewer.content else {
            panic!("missing browser")
        };
        check(b);
    })
}

#[gpui_kit::test]
fn oversized_open_search_and_navigation_never_edit_the_draft(cx: &mut TestAppContext) {
    use std::io::Write;
    let app = Fixture::new(cx, "draft");
    let path = app._home.path().join("只读.log");
    let mut log = fs::File::create(&path).unwrap();
    let block = "x".repeat(pages::BLOCK as usize - 2) + "\r\n";
    log.write_all("开始 Error 42\n".as_bytes()).unwrap();
    for _ in 0..crate::storage::OPEN_LIMIT / pages::BLOCK {
        log.write_all(block.as_bytes()).unwrap();
    }
    log.write_all(b"error 42\n").unwrap();
    drop(log);
    let digest = || {
        blake3::Hasher::new()
            .update_reader(fs::File::open(&path).unwrap())
            .unwrap()
            .finalize()
    };
    let before = digest();
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view
            .update(cx, |s, cx| s.open(vec![path.clone()], w, cx))
    })
    .unwrap();
    cx.run_until_parked();
    app.render(cx);
    browser(cx, &app, |b| {
        assert_eq!(b.page.as_ref().unwrap().nominal, 0)
    });
    app.shortcut(cx, "f");
    browser(cx, &app, |b| assert!(b.find.is_some()));
    app.input(cx, "error 42");
    app.key(cx, "enter");
    cx.run_until_parked();
    app.render(cx);
    browser(cx, &app, |b| {
        let f = b.find.as_ref().unwrap();
        assert_eq!(f.results.as_ref().unwrap().1.hits.len(), 2);
        assert_eq!(f.selected, Some(0));
        assert!(f.highlight.is_some());
    });
    app.key(cx, "f3");
    cx.run_until_parked();
    app.render(cx);
    browser(cx, &app, |b| {
        assert_eq!(b.find.as_ref().unwrap().selected, Some(1));
        assert_eq!(b.page.as_ref().unwrap().nominal, crate::storage::OPEN_LIMIT);
    });
    app.key(cx, "shift-enter");
    cx.run_until_parked();
    app.render(cx);
    browser(cx, &app, |b| {
        assert_eq!(b.find.as_ref().unwrap().selected, Some(0))
    });
    cx.update_window(app.window.into(), |_, w, cx| w.click("file-find-case", cx))
        .unwrap();
    cx.run_until_parked();
    browser(cx, &app, |b| {
        let f = b.find.as_ref().unwrap();
        assert_eq!(f.results.as_ref().unwrap().1.hits.len(), 1);
        assert_eq!(b.page.as_ref().unwrap().nominal, crate::storage::OPEN_LIMIT);
    });
    for width in [400., 640., 1100.] {
        cx.simulate_window_resize(app.window.into(), size(px(width), px(360.)));
        app.render(cx);
        cx.update_window(app.window.into(), |_, w, _| {
            let pane = w.find("preview-pane").bounds();
            for control in [
                "file-find",
                "file-find-case",
                "file-find-run",
                "file-find-status",
            ] {
                assert!(
                    pane.contains(&w.find(control).bounds().center()),
                    "{width}: {control}"
                );
            }
        })
        .unwrap();
    }
    app.key(cx, "escape");
    browser(cx, &app, |b| assert!(b.find.is_none()));
    app.key(cx, "escape");
    app.shortcut(cx, "f");
    cx.update(|cx| {
        let state = app.view.read(cx);
        assert!(state.tabs[0].search.as_ref().unwrap().visible());
        assert_eq!(state.snapshot(cx).tabs.len(), 1);
        assert!(state.layout.recent.is_empty());
    });
    assert_eq!(app.text(cx), "draft");
    assert_eq!(before, digest());
}

#[gpui_kit::test]
fn file_find_continues_after_dense_hits_and_extracts_whole_lines(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, "draft");
    let path = app._home.path().join("dense.log");
    let long = "开头".repeat(300) + "WARN 1 WARN";
    let text = "WARN\n".repeat(super::search::MAX_HITS) + &long + "\r\nother\r\nWARN 2\n";
    fs::write(&path, &text).unwrap();
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view
            .update(cx, |s, cx| s.open_read_only(path.clone(), false, w, cx))
    })
    .unwrap();
    cx.run_until_parked();
    app.render(cx);
    let click = |cx: &mut TestAppContext, id: &'static str| {
        cx.update_window(app.window.into(), |_, w, cx| w.click(id, cx))
            .unwrap();
        cx.run_until_parked();
        app.render(cx);
    };
    click(cx, "file-find");
    app.input(cx, "WARN");
    click(cx, "file-find-run");
    browser(cx, &app, |b| {
        let report = &b.find.as_ref().unwrap().results.as_ref().unwrap().1;
        assert_eq!(report.hits.len(), super::search::MAX_HITS);
        assert!(report.next.is_some());
    });
    cx.update(|cx| {
        app.view.update(cx, |s, cx| {
            s.scan_file(true, cx);
            s.scan_file(false, cx);
        })
    });
    cx.run_until_parked();
    app.render(cx);
    browser(cx, &app, |b| {
        let f = b.find.as_ref().unwrap();
        assert!(f.message.is_some() && !f.scanning());
        assert_eq!(f.selected, Some(0));
        assert!(f.highlight.is_some());
        assert!(f.results.as_ref().unwrap().1.next.is_some());
    });
    click(cx, "file-find-more");
    browser(cx, &app, |b| {
        let report = &b.find.as_ref().unwrap().results.as_ref().unwrap().1;
        assert_eq!(report.hits.len(), 3);
        assert_eq!(report.hits[0].line, 5001);
        assert!(report.next.is_none());
    });
    cx.update_window(app.window.into(), |_, w, cx| {
        w.click(("file-find-hit", 2usize), cx)
    })
    .unwrap();
    cx.run_until_parked();
    app.render(cx);
    browser(cx, &app, |b| {
        assert_eq!(b.find.as_ref().unwrap().selected, Some(2))
    });
    cx.update_window(app.window.into(), |_, w, cx| {
        w.click("file-find-new", cx);
        app.view.update(cx, |s, cx| s.scan_file(false, cx));
    })
    .unwrap();
    cx.run_until_parked();
    app.render(cx);
    browser(cx, &app, |b| {
        let f = b.find.as_ref().unwrap();
        assert!(f.message.is_some() && f.results.is_some());
        assert_eq!(f.selected, Some(2));
    });
    assert_eq!(app.text(cx), "draft");
    click(cx, "file-find-new");
    assert_eq!(app.text(cx), format!("{long}\nWARN 2"));
    cx.update(|cx| {
        let state = app.view.read(cx);
        assert!(state.tabs[1].dirty && state.tabs[1].doc.path.is_none());
    });
    app.key(cx, "ctrl-tab");
    assert_eq!(app.text(cx), "draft");
    assert_eq!(fs::read_to_string(path).unwrap(), text);
}

#[gpui_kit::test]
fn empty_file_find_refreshes_changed_page_and_navigation_never_rescans(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, "draft");
    let path = app._home.path().join("rotated.log");
    fs::write(&path, "old").unwrap();
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            s.open_read_only(path.clone(), false, w, cx);
            s.show_file_find(w, cx);
        });
    })
    .unwrap();
    cx.run_until_parked();
    app.render(cx);
    app.input(cx, "old");
    app.key(cx, "down");
    cx.run_until_parked();
    browser(cx, &app, |b| {
        assert!(b.find.as_ref().unwrap().results.is_none())
    });
    fs::write(&path, "rotated").unwrap();
    app.key(cx, "enter");
    cx.run_until_parked();
    app.render(cx);
    browser(cx, &app, |b| {
        assert_eq!(b.page.as_ref().unwrap().text, "rotated");
        assert!(
            b.find
                .as_ref()
                .unwrap()
                .results
                .as_ref()
                .unwrap()
                .1
                .hits
                .is_empty()
        );
    });
    fs::write(&path, "old again").unwrap();
    for key in ["f3", "shift-f3", "up", "down"] {
        app.key(cx, key);
        cx.run_until_parked();
        browser(cx, &app, |b| {
            let f = b.find.as_ref().unwrap();
            assert!(!f.scanning() && f.results.as_ref().unwrap().1.hits.is_empty());
        });
    }
    app.key(cx, "enter");
    cx.run_until_parked();
    browser(cx, &app, |b| {
        assert_eq!(b.page.as_ref().unwrap().text, "old again");
        assert_eq!(b.find.as_ref().unwrap().selected, Some(0));
    });
}

#[gpui_kit::test]
fn read_only_find_guards_composition_and_invalidates_stale_results(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, "draft");
    let path = app._home.path().join("query.txt");
    fs::write(&path, "原文\n文").unwrap();
    let field = cx
        .update_window(app.window.into(), |_, w, cx| {
            app.view.update(cx, |s, cx| {
                s.open_read_only(path.clone(), true, w, cx);
                s.show_file_find(w, cx);
                let Some(Content::Browser(b)) = &s.previewer.content else {
                    unreachable!()
                };
                b.find.as_ref().unwrap().input.clone()
            })
        })
        .unwrap();
    cx.run_until_parked();
    app.render(cx);
    cx.update_window(app.window.into(), |_, w, cx| {
        field.update(cx, |q, cx| {
            q.replace_and_mark_text_in_range(None, "wen", Some(3..3), w, cx)
        });
    })
    .unwrap();
    app.render(cx);
    for key in ["tab", "enter", "escape", "backspace", "space", "2"] {
        app.key(cx, key);
    }
    cx.update_window(app.window.into(), |_, w, cx| {
        assert!(app.view.read(cx).composing(cx));
        assert!(field.focus_handle(cx).is_focused(w));
        assert_eq!(field.read(cx).value().as_ref(), "wen");
        field.update(cx, |q, cx| q.replace_text_in_range(None, "文", w, cx));
    })
    .unwrap();
    cx.run_until_parked();
    app.render(cx);
    cx.update(|cx| {
        app.view.update(cx, |s, cx| {
            s.scan_file(false, cx);
            s.scan_file(false, cx);
        })
    });
    cx.run_until_parked();
    browser(cx, &app, |b| {
        assert!(!b.following);
        let f = b.find.as_ref().unwrap();
        assert!(f.results.is_none() && f.message.is_some() && !f.scanning());
    });
    app.key(cx, "enter");
    cx.run_until_parked();
    app.render(cx);
    browser(cx, &app, |b| {
        assert_eq!(b.find.as_ref().unwrap().selected, Some(0))
    });
    fs::write(&path, "replacement").unwrap();
    app.key(cx, "enter");
    cx.run_until_parked();
    browser(cx, &app, |b| {
        let f = b.find.as_ref().unwrap();
        assert!(f.results.is_none() && f.message.is_some() && f.highlight.is_none());
    });
    app.input(cx, "本");
    browser(cx, &app, |b| {
        assert!(b.find.as_ref().unwrap().message.is_none())
    });
    assert_eq!(app.text(cx), "draft");
}

#[gpui_kit::test]
fn reveal_and_toggle_share_narrow_windows_with_the_preview(cx: &mut TestAppContext) {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().canonicalize().unwrap();
    let file = root.join("note.md");
    fs::write(&file, "# title").unwrap();
    let layout = crate::Layout {
        root: Some(root),
        collapsed: false,
        ..Default::default()
    };
    let app = Fixture::restore(cx, layout, crate::storage::read(&file).unwrap().0, None);
    cx.simulate_window_resize(app.window.into(), size(px(950.), px(600.)));
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view
            .update(cx, |s, cx| s.show_preview(Kind::Markdown, w, cx));
    })
    .unwrap();
    let panes = |cx: &mut TestAppContext, tree, preview| {
        app.render(cx);
        cx.update_window(app.window.into(), |_, w, cx| {
            assert_eq!(w.try_find("explorer-root").is_some(), tree);
            assert_eq!(w.try_find("preview-pane").is_some(), preview);
            assert!(app.view.read(cx).previewer.is_open());
        })
        .unwrap();
    };
    panes(cx, false, true);
    app.shortcut(cx, "shift-e");
    panes(cx, true, false);
    app.shortcut(cx, "b");
    panes(cx, false, true);
    app.shortcut(cx, "b");
    panes(cx, true, false);
    cx.simulate_window_resize(app.window.into(), size(px(1600.), px(600.)));
    panes(cx, true, true);
}

#[gpui_kit::test]
fn comparison_distinguishes_matching_names_and_keeps_full_labels(cx: &mut TestAppContext) {
    let home = tempfile::tempdir().unwrap();
    let [active, other] = ["alpha", "beta"].map(|folder| {
        let dir = home.path().join(folder).join("src");
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("notes.txt");
        fs::write(&file, folder).unwrap();
        file.canonicalize().unwrap()
    });
    let right = crate::menus::display_path(&active);
    let left = crate::menus::display_path(&other);
    let app = Fixture::with_tab(cx, crate::storage::read(&active).unwrap().0, None);
    let (doc, text) = crate::storage::read(&other).unwrap();
    let target = cx
        .update_window(app.window.into(), |_, w, cx| {
            app.view.update(cx, |s, cx| {
                s.append(doc, text, false, None, w, cx);
                s.show_preview(Kind::Tabs, w, cx);
                s.tabs[1].id
            })
        })
        .unwrap();
    app.render(cx);
    cx.update_window(app.window.into(), |_, w, cx| {
        let row = ("compare-choice", target);
        assert_eq!(w.find(row).label(), Some(left.as_str()));
        w.click(row, cx);
    })
    .unwrap();
    cx.run_until_parked();
    app.render(cx);
    cx.update_window(app.window.into(), |_, w, cx| {
        let Some(Content::Diff(diff)) = &app.view.read(cx).previewer.content else {
            panic!("diff did not load");
        };
        let (a, b) = diff.folder_hints();
        assert_eq!(a.unwrap().replace('\\', "/"), "beta/src");
        assert_eq!(b.unwrap().replace('\\', "/"), "alpha/src");
        assert_eq!(w.find("diff-left").label(), Some(left.as_str()));
        assert_eq!(w.find("diff-right").label(), Some(right.as_str()));
    })
    .unwrap();
}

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
fn live_tail_filters_pause_count_resume_and_keep_selected_snapshot(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, "unsaved left");
    let path = app._home.path().join("live.log");
    let original = "info\nERROR 1\nERROR heartbeat\n超时 2\nER";
    fs::write(&path, original).unwrap();
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view
            .update(cx, |s, cx| s.open_read_only(path.clone(), true, w, cx));
    })
    .unwrap();
    let render = |cx: &mut TestAppContext| {
        cx.run_until_parked();
        app.render(cx);
        app.render(cx);
    };
    render(cx);
    let click = |cx: &mut TestAppContext, id: &'static str| {
        cx.update_window(app.window.into(), |_, w, cx| w.click(id, cx))
            .unwrap();
        render(cx);
    };
    click(cx, "tail-filter");
    app.input(cx, "error|超时");
    cx.update_window(app.window.into(), |_, w, cx| {
        let Some(Content::Browser(b)) = &app.view.read(cx).previewer.content else {
            panic!()
        };
        let field = b.filter.as_ref().unwrap().exclude.clone();
        field.update(cx, |q, cx| q.set_value("heartbeat", w, cx));
    })
    .unwrap();
    render(cx);
    browser(cx, &app, |b| {
        assert!(b.following && !b.paused);
        assert_eq!(b.filter_view().unwrap().visible_text(), "ERROR 1\n超时 2");
    });
    click(cx, "tail-save");
    click(cx, "tail-case");
    browser(cx, &app, |b| {
        assert_eq!(b.filter_view().unwrap().visible_text(), "超时 2")
    });
    click(cx, "tail-next-rule");
    click(cx, "tail-only");
    browser(cx, &app, |b| {
        assert_eq!(
            b.filter_view().unwrap().visible_text(),
            "info\nERROR 1\n超时 2\nER"
        )
    });
    click(cx, "tail-only");
    click(cx, "follow");
    fs::write(&path, format!("{original}ROR 3\ninfo\n超时 4\n")).unwrap();
    cx.executor().advance_clock(Duration::from_millis(900));
    render(cx);
    browser(cx, &app, |b| {
        assert!(b.paused);
        assert_eq!(b.filter_view().unwrap().visible_text(), "ERROR 1\n超时 2");
        assert_eq!(b.added_matches(), Some(2));
    });
    click(cx, "follow");
    browser(cx, &app, |b| {
        assert!(!b.paused);
        assert_eq!(
            b.filter_view().unwrap().visible_text(),
            "ERROR 1\n超时 2\nERROR 3\n超时 4"
        );
    });
    for row in [0usize, 2] {
        cx.update_window(app.window.into(), |_, w, cx| {
            w.click(("page-line", row), cx)
        })
        .unwrap();
        render(cx);
    }
    browser(cx, &app, |b| {
        assert!(b.paused && b.selection.rows.len() == 2)
    });
    fs::write(&path, "new\n").unwrap();
    cx.executor().advance_clock(Duration::from_millis(900));
    render(cx);
    browser(cx, &app, |b| {
        assert!(b.pending.is_some() && b.added_matches().is_none())
    });
    click(cx, "extract-page-selection");
    assert_eq!(app.text(cx), "ERROR 1\nERROR 3");
    assert_eq!(fs::read_to_string(&path).unwrap(), "new\n");
    app.key(cx, "ctrl-tab");
    assert_eq!(app.text(cx), "unsaved left");
    click(cx, "follow");
    browser(cx, &app, |b| {
        assert!(b.filter_view().unwrap().visible.is_empty());
        assert!(b.selection.rows.is_empty());
    });
}

#[gpui_kit::test]
fn tail_advances_only_with_its_index_and_coalesces_polls_while_filtering(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, "draft");
    let path = app._home.path().join("busy.log");
    fs::write(&path, "info\nERROR 1\n").unwrap();
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            s.open_read_only(path.clone(), true, w, cx);
            s.toggle_log_filter(w, cx);
        });
    })
    .unwrap();
    cx.run_until_parked();
    app.render(cx);
    app.input(cx, "ERROR");
    cx.run_until_parked();
    let poll = |count: usize| {
        let mut text = "info\n".to_owned();
        for n in 1..=count {
            text.push_str(&format!("ERROR {n}\n"));
        }
        fs::write(&path, text).unwrap();
        pages::read(&path, pages::Location::End, None).unwrap()
    };
    let (page, index) = cx.update(|cx| {
        app.view.update(cx, |s, cx| {
            let Some(Content::Browser(b)) = &s.previewer.content else {
                panic!()
            };
            let page = b.page.clone().unwrap();
            let index = b.filter_view().unwrap().clone();
            assert_eq!(index.visible_text(), "ERROR 1");
            for n in 2..=3 {
                assert!(s.previewer.receive_page(Ok(poll(n))));
                s.refresh_log_filter(cx);
                let Some(Content::Browser(b)) = &s.previewer.content else {
                    panic!()
                };
                assert!(b.displays(&page, Some(&index)));
                assert!(!b.displays(&page, None));
            }
            // Freeze the still-visible snapshot before either worker can publish.
            s.select_log_line(&page, Some(&index), 0, false, cx);
            (page, index)
        })
    });
    cx.run_until_parked();
    browser(cx, &app, |b| {
        assert!(b.paused && b.displays(&page, Some(&index)));
        assert_eq!(b.selection.rows.len(), 1);
        assert_eq!(b.added_matches(), Some(2));
    });
    cx.update(|cx| {
        app.view.update(cx, |s, cx| {
            assert!(s.previewer.receive_page(Ok(poll(4))));
            s.refresh_log_filter(cx);
            s.previewer.pause(false);
            let Some(Content::Browser(b)) = &s.previewer.content else {
                panic!()
            };
            assert!(b.displays(&page, Some(&index)) && b.selection.rows.is_empty());
            assert!(s.previewer.receive_page(Ok(poll(5))));
            s.refresh_log_filter(cx);
        })
    });
    cx.run_until_parked();
    cx.update(|cx| {
        app.view.update(cx, |s, cx| {
            // Discard a delayed click from the previous rendered page.
            s.select_log_line(&page, Some(&index), 0, false, cx);
            let Some(Content::Browser(b)) = &s.previewer.content else {
                panic!()
            };
            assert!(!b.paused && b.pending.is_none() && b.selection.rows.is_empty());
            assert_eq!(b.filter_view().unwrap().visible.len(), 5);
        })
    });
}

#[gpui_kit::test]
fn log_filter_composition_blocks_mode_changes_and_rule_is_reusable(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, "draft");
    let path = app._home.path().join("filter.log");
    fs::write(&path, "错误\ninfo\n").unwrap();
    let open = |cx: &mut TestAppContext| {
        cx.update_window(app.window.into(), |_, w, cx| {
            app.view.update(cx, |s, cx| {
                s.open_read_only(path.clone(), true, w, cx);
                s.toggle_log_filter(w, cx);
                let Some(Content::Browser(b)) = &s.previewer.content else {
                    panic!()
                };
                b.filter.as_ref().unwrap().include.clone()
            })
        })
        .unwrap()
    };
    let field = open(cx);
    cx.run_until_parked();
    app.render(cx);
    cx.update_window(app.window.into(), |_, w, cx| {
        field.update(cx, |q, cx| {
            q.replace_and_mark_text_in_range(None, "cuo", Some(3..3), w, cx)
        });
    })
    .unwrap();
    app.render(cx);
    app.key(cx, "escape");
    app.shortcut(cx, "f");
    cx.update_window(app.window.into(), |_, w, cx| {
        assert!(app.view.read(cx).composing(cx));
        assert!(field.focus_handle(cx).is_focused(w));
        field.update(cx, |q, cx| q.replace_text_in_range(None, "错误", w, cx));
    })
    .unwrap();
    cx.run_until_parked();
    app.render(cx);
    cx.update_window(app.window.into(), |_, w, cx| w.click("tail-save", cx))
        .unwrap();
    cx.update(|cx| app.view.update(cx, |s, _| s.previewer.reset(None)));
    let next = open(cx);
    cx.run_until_parked();
    app.render(cx);
    cx.update_window(app.window.into(), |_, w, cx| w.click("tail-next-rule", cx))
        .unwrap();
    cx.run_until_parked();
    app.render(cx);
    cx.update(|cx| assert_eq!(next.read(cx).value().as_ref(), "错误"));
    browser(cx, &app, |b| {
        assert_eq!(b.filter_view().unwrap().visible_text(), "错误")
    });
    for width in [400., 640., 1100.] {
        cx.simulate_window_resize(app.window.into(), size(px(width), px(420.)));
        app.render(cx);
        cx.update_window(app.window.into(), |_, w, _| {
            let pane = w.find("preview-pane").bounds();
            for id in [
                "tail-filter",
                "tail-case",
                "tail-only",
                "tail-save",
                "tail-next-rule",
                "follow",
            ] {
                assert!(pane.contains(&w.find(id).bounds().center()), "{id} {width}");
            }
        })
        .unwrap();
    }
    app.shortcut(cx, "f");
    app.input(cx, "info");
    app.key(cx, "enter");
    cx.run_until_parked();
    browser(cx, &app, |b| {
        assert!(!b.following && b.filter.is_none());
        assert_eq!(b.find.as_ref().unwrap().selected, Some(0));
    });
}

#[gpui_kit::test]
fn keyboard_selection_expands_in_the_frozen_page(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, "draft");
    let path = app._home.path().join("keys.log");
    fs::write(&path, "first\nsecond\nthird\n").unwrap();
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view
            .update(cx, |s, cx| s.open_read_only(path, true, w, cx))
    })
    .unwrap();
    cx.run_until_parked();
    app.render(cx);
    app.key(cx, "up");
    app.key(cx, "shift-up");
    browser(cx, &app, |b| {
        assert!(b.paused);
        assert_eq!(b.selection.rows.iter().copied().collect::<Vec<_>>(), [1, 2]);
    });
    app.key(cx, "shift-down");
    browser(cx, &app, |b| assert_eq!(b.selection.rows.len(), 1));
    app.key(cx, "escape");
    browser(cx, &app, |b| assert!(b.selection.rows.is_empty()));
    assert_eq!(app.text(cx), "draft");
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

#[gpui_kit::test]
fn disk_comparison_uses_the_read_encoding_before_conversion_is_saved(cx: &mut TestAppContext) {
    let home = tempfile::tempdir().unwrap();
    let file = home.path().join("note.txt");
    fs::write(&file, "é").unwrap();
    let app = Fixture::with_tab(cx, crate::storage::read(&file).unwrap().0, None);
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            s.convert_encoding("Windows-1252", w, cx);
            s.show_preview(Kind::Disk, w, cx);
        })
    })
    .unwrap();
    cx.run_until_parked();
    cx.update(|cx| {
        let s = app.view.read(cx);
        assert!(s.tabs[0].dirty);
        assert_eq!(s.tabs[0].doc.encoding, "Windows-1252");
        assert_eq!(s.tabs[0].doc.disk_encoding(), "UTF-8");
        let Some(Content::Diff(diff)) = &s.previewer.content else {
            panic!("disk comparison missing");
        };
        assert_eq!(diff.model.old, "é");
        assert_eq!(diff.model.new, "é");
        assert!(diff.model.hunks.is_empty());
    });
    assert_eq!(fs::read_to_string(&file).unwrap(), "é");
}

#[gpui_kit::test]
fn markdown_limit_tracks_disk_size_in_both_directions_after_save(cx: &mut TestAppContext) {
    let home = tempfile::tempdir().unwrap();
    let file = home.path().join("note.md");
    let paragraph = "note ".repeat(102) + "\n\n";
    let body = paragraph.repeat(crate::LARGE / 2 / paragraph.len());
    fs::write(&file, &body).unwrap();
    let app = Fixture::with_tab(cx, crate::storage::read(&file).unwrap().0, None);
    for (encoding, over_limit) in [("UTF-16 LE", true), ("UTF-8", false)] {
        let revision = cx
            .update_window(app.window.into(), |_, w, cx| {
                app.view.update(cx, |s, cx| {
                    s.convert_encoding(encoding, w, cx);
                    if !s.previewer.is_open() {
                        s.show_preview(Kind::Markdown, w, cx);
                    }
                    s.tabs[0].revision
                })
            })
            .unwrap();
        // Let the pre-save preview cache this revision at the old disk size.
        app.render(cx);
        cx.executor().advance_clock(Duration::from_millis(200));
        cx.run_until_parked();
        cx.update_window(app.window.into(), |_, w, cx| {
            app.view.update(cx, |s, cx| {
                let Some(Content::Markdown { limited, .. }) = &s.previewer.content else {
                    panic!("preview missing before save");
                };
                assert_ne!(*limited, over_limit);
                s.save(0, false, false, w, cx);
            });
        })
        .unwrap();
        cx.run_until_parked();
        app.render(cx);
        cx.executor().advance_clock(Duration::from_millis(200));
        cx.run_until_parked();
        cx.update(|cx| {
            let s = app.view.read(cx);
            assert_eq!(s.tabs[0].revision, revision);
            assert_eq!(s.tabs[0].doc.large_on_disk, over_limit);
            let Some(Content::Markdown { limited, text, .. }) = &s.previewer.content else {
                panic!("preview missing after save");
            };
            assert_eq!(*limited, over_limit);
            assert_eq!(text.as_deref(), (!over_limit).then_some(body.as_str()));
        });
    }
}

#[gpui_kit::test]
fn disk_comparison_tracks_conflict_bytes_even_when_the_editor_stays_unchanged(
    cx: &mut TestAppContext,
) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().canonicalize().unwrap().join("test.txt");
    fs::write(&path, "first").unwrap();
    let doc = crate::storage::read(&path).unwrap().0;
    let app = Fixture::with_tab(cx, doc, Some("second".into()));
    let check = |cx: &mut TestAppContext| {
        cx.update_window(app.window.into(), |_, w, cx| {
            app.view
                .update(cx, |s, cx| s.read_again(0, false, None, w, cx));
        })
        .unwrap();
        cx.run_until_parked();
        app.render(cx);
    };
    let compare = |cx: &mut TestAppContext| {
        cx.update_window(app.window.into(), |_, w, cx| {
            w.click("conflict-compare", cx)
        })
        .unwrap();
        cx.run_until_parked();
        app.render(cx);
    };
    let snapshot = |cx: &mut TestAppContext, old: &str, current: bool| {
        cx.update(|cx| {
            let s = app.view.read(cx);
            let Some(Content::Diff(d)) = &s.previewer.content else {
                panic!("expected a disk snapshot")
            };
            assert_eq!(d.model.old, old);
            assert_eq!(d.model.new, "second");
            assert_eq!(d.model.hunks.is_empty(), old == "second");
            assert_eq!(d.sources.iter().all(|k| k.current(s)), current);
            assert_eq!(s.stale_disk_comparison(s.tabs[0].id), !current);
        });
    };
    fs::write(&path, "second").unwrap();
    check(cx);
    compare(cx);
    snapshot(cx, "second", true);
    check(cx);
    snapshot(cx, "second", true);
    fs::write(&path, "third").unwrap();
    check(cx);
    snapshot(cx, "second", false);
    compare(cx);
    snapshot(cx, "third", true);
    fs::remove_file(&path).unwrap();
    check(cx);
    snapshot(cx, "third", false);
    assert_eq!(app.text(cx), "second");
}

#[gpui_kit::test]
fn saving_without_an_edit_invalidates_the_previous_disk_side(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.txt");
    fs::write(&path, "original").unwrap();
    let doc = crate::storage::read(&path).unwrap().0;
    let app = Fixture::with_tab(cx, doc, Some("edited".into()));
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view
            .update(cx, |s, cx| s.show_preview(Kind::Disk, w, cx));
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| s.save(0, false, false, w, cx));
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(fs::read(&path).unwrap(), b"edited");
    cx.update(|cx| {
        let s = app.view.read(cx);
        let Some(Content::Diff(d)) = &s.previewer.content else {
            panic!("expected the previous snapshot")
        };
        assert_eq!(d.model.old, "original");
        assert!(d.sources.iter().any(|k| !k.current(s)));
    });
}

#[gpui_kit::test]
fn log_filters_and_file_find_keep_literal_tabs_and_reject_multiline_queries(
    cx: &mut TestAppContext,
) {
    let app = Fixture::new(cx, "draft");
    let path = app._home.path().join("tabs.log");
    fs::write(&path, "AB\nA\tB\nA\tB\tC\n").unwrap();
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            s.open_read_only(path, true, w, cx);
            s.toggle_log_filter(w, cx);
        });
    })
    .unwrap();
    cx.run_until_parked();
    app.render(cx);
    app.input(cx, "A\tB");
    app.key(cx, "enter");
    browser(cx, &app, |b| {
        assert_eq!(b.filter_view().unwrap().visible_text(), "A\tB\nA\tB\tC");
    });
    app.input(cx, "\nC");
    browser(cx, &app, |b| assert!(b.filter_view().is_none()));
    app.shortcut(cx, "a");
    app.input(cx, "A\tB");
    browser(cx, &app, |b| {
        assert_eq!(b.filter_view().unwrap().visible.len(), 2)
    });
    app.shortcut(cx, "f");
    app.input(cx, "A\tB\nC");
    app.key(cx, "enter");
    cx.run_until_parked();
    browser(cx, &app, |b| {
        assert!(b.find.as_ref().unwrap().results.is_none());
        assert!(b.following);
    });
    app.shortcut(cx, "a");
    app.input(cx, "A\tB");
    app.key(cx, "enter");
    cx.run_until_parked();
    browser(cx, &app, |b| {
        let report = &b.find.as_ref().unwrap().results.as_ref().unwrap().1;
        assert_eq!(report.hits.len(), 2);
        assert_eq!(report.hits[0].line, 2);
    });
    assert_eq!(app.text(cx), "draft");
}

#[gpui_kit::test]
fn file_find_normalizes_carriage_returns_in_new_drafts(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, "draft");
    let path = app._home.path().join("test.log");
    let original = "step1\rstep2\r\nskip\nstep2\rstep3\n";
    fs::write(&path, original).unwrap();
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            s.open_read_only(path.clone(), false, w, cx);
            s.show_file_find(w, cx);
        });
    })
    .unwrap();
    cx.run_until_parked();
    app.render(cx);
    app.input(cx, "step2");
    app.key(cx, "enter");
    cx.run_until_parked();
    app.render(cx);
    cx.update_window(app.window.into(), |_, w, cx| w.click("file-find-new", cx))
        .unwrap();
    cx.run_until_parked();
    assert_eq!(app.text(cx), "step1\nstep2\nstep2\nstep3");
    assert_eq!(fs::read_to_string(path).unwrap(), original);
    app.key(cx, "ctrl-tab");
    assert_eq!(app.text(cx), "draft");
}

#[gpui_kit::test]
fn selected_log_rows_use_lf_in_drafts_without_changing_the_page(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, "draft");
    let path = app._home.path().join("tail.log");
    let original = "start\rprogress\r\r\nskip\nother\r";
    fs::write(&path, original).unwrap();
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view
            .update(cx, |s, cx| s.open_read_only(path.clone(), true, w, cx));
    })
    .unwrap();
    cx.run_until_parked();
    app.render(cx);
    for row in [0usize, 2] {
        cx.update_window(app.window.into(), |_, w, cx| {
            w.click(("page-line", row), cx)
        })
        .unwrap();
        app.render(cx);
    }
    cx.update_window(app.window.into(), |_, w, cx| {
        w.click("copy-page-selection", cx);
        assert_eq!(
            cx.read_from_clipboard().unwrap().text().unwrap(),
            "start\rprogress\r\nother\r"
        );
    })
    .unwrap();
    app.render(cx);
    cx.update_window(app.window.into(), |_, w, cx| {
        w.click("extract-page-selection", cx)
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(app.text(cx), "start\nprogress\n\nother\n");
    browser(cx, &app, |b| {
        assert!(b.paused);
        assert_eq!(b.page.as_ref().unwrap().text, original);
    });
    assert_eq!(fs::read_to_string(path).unwrap(), original);
}

#[gpui_kit::test]
fn placeholder_comparison_rejects_session_files_and_their_hard_links(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, "draft");
    let path = app
        ._home
        .path()
        .canonicalize()
        .unwrap()
        .join("session.json");
    fs::write(&path, "synthetic reserved copy").unwrap();
    let alias = path.with_file_name("alias.txt");
    fs::hard_link(&path, &alias).unwrap();
    for path in [path, alias] {
        cx.update_window(app.window.into(), |_, w, cx| {
            app.view.update(cx, |s, cx| {
                assert!(s.store.is_internal(&path));
                let doc = crate::Document {
                    path: Some(path),
                    ..Default::default()
                };
                s.append(doc, String::new(), false, None, w, cx);
                let other = s.tabs.last().unwrap();
                assert!(other.placeholder());
                let id = other.id;
                s.show_preview(Kind::Tabs, w, cx);
                s.compare_tab(id, cx);
            });
        })
        .unwrap();
        cx.run_until_parked();
        cx.update(|cx| {
            let s = app.view.read(cx);
            assert!(matches!(
                &s.previewer.content,
                Some(Content::Error(message)) if message.contains("Reserved session path")
            ));
        });
    }
}

#[gpui_kit::test]
fn file_find_only_copies_a_prepared_snapshot_on_click(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, "draft");
    let path = app._home.path().join("test.log");
    fs::write(&path, "step2\n").unwrap();
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            s.open_read_only(path.clone(), false, w, cx);
            s.show_file_find(w, cx);
        });
    })
    .unwrap();
    cx.run_until_parked();
    app.render(cx);
    app.input(cx, "step2");
    cx.update(|cx| cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string("older".into())));
    app.key(cx, "enter");
    cx.run_until_parked();
    app.render(cx);
    cx.update_window(app.window.into(), |_, w, cx| {
        assert_eq!(cx.read_from_clipboard().unwrap().text().unwrap(), "older");
        w.click("file-find-copy", cx);
        assert_eq!(cx.read_from_clipboard().unwrap().text().unwrap(), "step2");
        cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string("newer".into()));
    })
    .unwrap();
    cx.run_until_parked();
    cx.update(|cx| assert_eq!(cx.read_from_clipboard().unwrap().text().unwrap(), "newer"));
    app.render(cx);
    cx.update_window(app.window.into(), |_, w, cx| w.click("file-find-copy", cx))
        .unwrap();
    cx.update(|cx| assert_eq!(cx.read_from_clipboard().unwrap().text().unwrap(), "step2"));
}

#[gpui_kit::test]
fn confirmed_reload_checks_visible_disk_bytes_before_the_watcher_fires(cx: &mut TestAppContext) {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("dirty.txt");
    fs::write(&path, "first").unwrap();
    let doc = crate::storage::read(&path).unwrap().0;
    let app = Fixture::with_tab(cx, doc, Some("draft".into()));
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view
            .update(cx, |s, cx| s.show_preview(Kind::Disk, w, cx));
    })
    .unwrap();
    cx.run_until_parked();
    fs::write(&path, "unseen").unwrap();
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            assert!(s.compared_fingerprint(s.tabs[0].id).is_some());
            s.read_again(0, true, None, w, cx);
        });
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(app.text(cx), "draft");
    cx.update(|cx| {
        let s = app.view.read(cx);
        assert!(s.tabs[0].dirty);
        assert!(s.stale_disk_comparison(s.tabs[0].id));
    });
}

#[gpui_kit::test]
fn editing_during_legacy_reload_allows_comparing_a_later_version(cx: &mut TestAppContext) {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("legacy.txt");
    fs::write(&path, "first").unwrap();
    let mut doc = crate::storage::read(&path).unwrap().0;
    doc.fingerprint = None;
    let app = Fixture::with_tab(cx, doc, Some("draft".into()));
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            s.read_again(0, true, None, w, cx);
            s.tabs[0].editor.update(cx, |e, cx| e.insert("new ", w, cx));
        });
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(app.text(cx), "new draft");
    fs::write(&path, "second").unwrap();
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            s.read_again(0, false, None, w, cx);
            s.show_preview(Kind::Disk, w, cx);
        });
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            assert!(s.tabs[0].doc.fingerprint.is_none());
            assert!(s.compared_fingerprint(s.tabs[0].id).is_some());
            s.read_again(0, true, None, w, cx);
        });
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(app.text(cx), "second");
}

#[gpui_kit::test]
fn disk_checks_invalidate_legacy_comparisons_without_trusting_the_draft(cx: &mut TestAppContext) {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("old.txt");
    fs::write(&path, "second").unwrap();
    let mut doc = crate::storage::read(&path).unwrap().0;
    doc.fingerprint = None;
    let app = Fixture::with_tab(cx, doc, Some("second".into()));
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view
            .update(cx, |s, cx| s.show_preview(Kind::Disk, w, cx));
    })
    .unwrap();
    cx.run_until_parked();
    app.render(cx);
    cx.update(|cx| {
        let s = app.view.read(cx);
        assert!(s.tabs[0].doc.fingerprint.is_none());
        assert!(matches!(&s.previewer.content, Some(Content::Diff(d)) if d.model.hunks.is_empty()));
        assert!(!s.stale_disk_comparison(s.tabs[0].id));
    });
    fs::write(&path, "third").unwrap();
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view
            .update(cx, |s, cx| s.read_again(0, false, None, w, cx));
    })
    .unwrap();
    cx.run_until_parked();
    app.render(cx);
    assert_eq!(app.text(cx), "second");
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            assert!(s.stale_disk_comparison(s.tabs[0].id));
            // A notification between dispatch and completion is significant too.
            s.show_preview(Kind::Disk, w, cx);
            s.read_again(0, false, None, w, cx);
        });
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            assert!(s.stale_disk_comparison(s.tabs[0].id));
            s.show_preview(Kind::Disk, w, cx);
        });
    })
    .unwrap();
    cx.run_until_parked();
    cx.update(|cx| {
        let s = app.view.read(cx);
        assert!(!s.stale_disk_comparison(s.tabs[0].id));
        assert!(
            matches!(&s.previewer.content, Some(Content::Diff(d)) if !d.model.hunks.is_empty())
        );
        assert!(s.tabs[0].dirty);
        assert!(s.tabs[0].doc.fingerprint.is_none());
    });
    assert_eq!(app.text(cx), "second");
    assert_eq!(fs::read_to_string(&path).unwrap(), "third");

    // A failed explicit read invalidates the comparison even without a
    // notification. Restoring the file must allow a fresh comparison.
    let parked = tmp.path().join("parked.txt");
    fs::rename(&path, &parked).unwrap();
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view
            .update(cx, |s, cx| s.read_again(0, true, None, w, cx));
    })
    .unwrap();
    cx.run_until_parked();
    cx.update(|cx| {
        let s = app.view.read(cx);
        assert!(s.stale_disk_comparison(s.tabs[0].id));
    });
    fs::rename(parked, &path).unwrap();
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view
            .update(cx, |s, cx| s.show_preview(Kind::Disk, w, cx));
    })
    .unwrap();
    cx.run_until_parked();
    cx.update(|cx| {
        let s = app.view.read(cx);
        assert!(s.compared_fingerprint(s.tabs[0].id).is_some());
    });

    // A confirmed reload must not discard this draft for unseen bytes,
    // even if the watcher is late or fires during the read.
    for notify in [false, true] {
        fs::write(&path, "fourth").unwrap();
        cx.update_window(app.window.into(), |_, w, cx| {
            app.view.update(cx, |s, cx| {
                s.read_again(0, true, None, w, cx);
                if notify {
                    s.read_again(0, false, None, w, cx);
                }
            });
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(app.text(cx), "second");
        cx.update(|cx| {
            let s = app.view.read(cx);
            assert!(s.tabs[0].dirty);
            assert!(s.tabs[0].doc.fingerprint.is_none());
            assert!(s.stale_disk_comparison(s.tabs[0].id));
        });
    }
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view
            .update(cx, |s, cx| s.show_preview(Kind::Disk, w, cx));
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view
            .update(cx, |s, cx| s.read_again(0, true, None, w, cx));
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(app.text(cx), "fourth");
    cx.update(|cx| assert!(!app.view.read(cx).tabs[0].dirty));
}

#[gpui_kit::test]
fn file_find_drafts_preserve_bare_cr_before_row_separators_and_at_eof(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, "draft");
    let path = app._home.path().join("mixed.log");
    let raw = "hit1\r\r\nskip\nhit2\r\r\r\nhit3\r\nhit4\r";
    fs::write(&path, raw).unwrap();
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            s.open_read_only(path.clone(), false, w, cx);
            s.show_file_find(w, cx);
        });
    })
    .unwrap();
    cx.run_until_parked();
    app.render(cx);
    app.input(cx, "hit");
    app.key(cx, "enter");
    cx.run_until_parked();
    app.render(cx);
    cx.update_window(app.window.into(), |_, w, cx| {
        w.click("file-find-copy", cx);
        assert_eq!(
            cx.read_from_clipboard().unwrap().text().unwrap(),
            "hit1\r\nhit2\r\r\nhit3\nhit4\r"
        );
    })
    .unwrap();
    app.render(cx);
    cx.update_window(app.window.into(), |_, w, cx| w.click("file-find-new", cx))
        .unwrap();
    cx.run_until_parked();
    assert_eq!(app.text(cx), "hit1\n\nhit2\n\n\nhit3\nhit4\n");
    assert_eq!(fs::read_to_string(path).unwrap(), raw);
}

#[gpui_kit::test]
fn sidebar_and_resize_keep_the_composing_preview_visible(cx: &mut TestAppContext) {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let path = root.join("log.txt");
    fs::write(&path, "original").unwrap();
    let layout = crate::Layout {
        root: Some(root),
        collapsed: false,
        ..Default::default()
    };
    let app = Fixture::restore(cx, layout, crate::storage::read(&path).unwrap().0, None);
    cx.simulate_window_resize(app.window.into(), size(px(1600.), px(600.)));
    let field = cx
        .update_window(app.window.into(), |_, w, cx| {
            app.view.update(cx, |s, cx| {
                s.open_read_only(path, true, w, cx);
                s.show_file_find(w, cx);
                let Some(Content::Browser(b)) = &s.previewer.content else {
                    unreachable!()
                };
                b.find.as_ref().unwrap().input.clone()
            })
        })
        .unwrap();
    cx.run_until_parked();
    app.render(cx);
    cx.update_window(app.window.into(), |_, w, cx| {
        assert!(w.try_find("preview-pane").is_some());
        app.view.update(cx, |s, cx| s.show_sidebar(cx));
        field.update(cx, |q, cx| {
            q.replace_and_mark_text_in_range(None, "wen", Some(3..3), w, cx)
        });
    })
    .unwrap();
    cx.simulate_window_resize(app.window.into(), size(px(800.), px(600.)));
    app.render(cx);
    cx.update_window(app.window.into(), |_, w, _| {
        assert!(w.try_find("preview-pane").is_some());
    })
    .unwrap();
    app.shortcut(cx, "b");
    cx.update_window(app.window.into(), |_, w, cx| {
        let s = app.view.read(cx);
        assert!(s.composing(cx));
        assert!(w.try_find("preview-pane").is_some());
        assert_eq!(field.read(cx).value().as_ref(), "wen");
        assert!(field.focus_handle(cx).is_focused(w));
        field.update(cx, |q, cx| q.replace_text_in_range(None, "文", w, cx));
    })
    .unwrap();
    app.render(cx);
    app.shortcut(cx, "b");
    cx.update_window(app.window.into(), |_, w, cx| {
        assert!(!app.view.read(cx).composing(cx));
        assert_eq!(field.read(cx).value().as_ref(), "文");
        assert!(w.try_find("preview-pane").is_none());
    })
    .unwrap();
}
