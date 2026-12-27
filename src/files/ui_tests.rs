use crate::ui_tests::Fixture;
use crate::{Layout, Saved, Snapshot, session, storage};
use gpui_kit::{AppContext, TestAppContext};
use rfd::MessageDialogResult;
use std::fs;

mod close;
mod permissions;

// Opt in with both bench and ui-tests. Compare the same host/build profile.
// This isolates CPU and file-system work from compositor/frame scheduling.
#[cfg(feature = "bench")]
#[gpui_kit::test]
fn profile_tab_workloads(cx: &mut TestAppContext) {
    use gpui_kit::{px, size};
    use std::time::Instant;
    fn summary(mut ms: Vec<f64>) -> (f64, f64) {
        ms.sort_by(f64::total_cmp);
        let median = (ms[(ms.len() - 1) / 2] + ms[ms.len() / 2]) / 2.;
        (median, ms[(ms.len() * 95).div_ceil(100) - 1])
    }
    let tmp = tempfile::tempdir().unwrap();
    let text = format!("{:<63}\n", "Runepad 0123456789 abcdef ").repeat(256);
    let paths: Vec<_> = (1..=32)
        .map(|n| {
            let path = tmp.path().join(format!("tab-{n:02}.txt"));
            fs::write(&path, &text).unwrap();
            path
        })
        .collect();
    let app = Fixture::with_tab(cx, crate::Document::default(), None);
    cx.simulate_window_resize(app.window.into(), size(px(800.), px(600.)));
    let mut disk = vec![];
    let mut identity = vec![];
    let mut apply = vec![];
    let mut frames = vec![];
    let mut full_frames = vec![];
    for run in 0..7 {
        let t = Instant::now();
        let batch = super::Opened::batch(paths.clone(), &[]);
        disk.push(t.elapsed().as_secs_f64() * 1000.);
        cx.update_window(app.window.into(), |_, w, cx| {
            app.view.update(cx, |s, cx| {
                let t = Instant::now();
                let batch = super::CheckedOpen::prepare(batch, &[], &s.store);
                identity.push(t.elapsed().as_secs_f64() * 1000.);
                s.tabs.clear();
                s.layout.active = 0;
                s.layout.recent.clear();
                let t = Instant::now();
                s.accept_files(batch, None, w, cx);
                apply.push(t.elapsed().as_secs_f64() * 1000.);
                assert_eq!(s.tabs.len(), 32);
                assert_eq!(s.layout.active, 31);
            });
        })
        .unwrap();
        cx.run_until_parked();
        app.render(cx);
        // Compare the visible strip and the complete keyboard traversal
        // list on the same documents. Alternate order to balance warmup.
        for full in [run % 2 == 0, run % 2 != 0] {
            let toggle = if cfg!(target_os = "macos") {
                "alt-shift-m"
            } else {
                "ctrl-m"
            };
            if cx.update(|cx| app.view.read(cx).tabs[0].commands.tab_moves_focus()) != full {
                for _ in 0..32 {
                    app.key(cx, toggle);
                    app.key(cx, "ctrl-tab");
                }
            }
            cx.update(|cx| {
                app.view.update(cx, |s, _| {
                    assert!(s.tabs.iter().all(|t| t.commands.tab_moves_focus() == full));
                    assert_eq!(s.layout.active, 31);
                    s.notice = None;
                })
            });
            app.render(cx);
            let samples = if full { &mut full_frames } else { &mut frames };
            // Each batch creates fresh editor entities. Warm all 32 once
            // in each mode, independent of the keys used to enter it.
            for step in 0..64 {
                let t = Instant::now();
                cx.update_window(app.window.into(), |_, w, cx| {
                    app.view.update(cx, |s, cx| s.step(true, w, cx));
                })
                .unwrap();
                app.render(cx);
                if run > 0 && step >= 32 {
                    samples.push(t.elapsed().as_secs_f64() * 1000.);
                }
            }
        }
    }
    eprintln!(
        "tabs32 median/p95 ms: disk {:?}, identity {:?}, apply after identity {:?}, visible switch+frame {:?}, full switch+frame {:?}",
        summary(disk),
        summary(identity),
        summary(apply),
        summary(frames),
        summary(full_frames)
    );
}

fn inactive_file(doc: storage::Document) -> Snapshot<String> {
    Snapshot {
        version: 1,
        layout: Layout {
            active: 1,
            views: vec![session::ViewState {
                selections: vec![(1..5, true)],
                scroll: (0., -120.),
            }],
            ..Default::default()
        },
        tabs: vec![
            Saved {
                doc,
                draft: None,
                position: (0, 1),
            },
            Saved {
                doc: storage::Document::default(),
                draft: Some("draft".into()),
                position: (0, 0),
            },
        ],
    }
}

#[gpui_kit::test]
fn startup_command_file_defers_prewrap_of_the_restored_large_draft(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let paths = batch_files(dir.path(), 2);
    let mut saved = inactive_file(storage::read(&paths[0]).unwrap().0);
    saved.tabs[1].draft = Some("0123456789abcde\n".repeat(crate::LARGE / 16));
    let app = Fixture::with_launch(
        cx,
        saved,
        vec![paths[0].clone(), paths[1].clone(), paths[0].clone()],
    );
    assert_eq!(app.text(cx), "document 0");
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            assert_eq!(s.layout.active, 0);
            assert_eq!(s.layout.recent, paths);
            assert_eq!(s.tabs.len(), 3);
            assert_eq!(s.tabs[0].editor.read(cx).selections(), [(1..5, true)]);
            let draft = &s.tabs[1];
            assert!(draft.dirty);
            let state = draft.editor.read(cx);
            assert_eq!(state.text().len(), crate::LARGE);
            assert_eq!(state.display_map().text().len(), 0);
            s.activate(1, w, cx);
            let state = s.tabs[1].editor.read(cx);
            assert_eq!(state.display_map().text().len(), crate::LARGE);
        });
    })
    .unwrap();
}

#[gpui_kit::test]
fn startup_failed_or_preview_only_opens_keep_the_saved_active_tab(cx: &mut TestAppContext) {
    use gpui_kit::Focusable;
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("missing.txt");
    let log = dir.path().join("large.log");
    fs::write(&log, "example\n".repeat(17_000)).unwrap();
    fs::OpenOptions::new()
        .write(true)
        .open(&log)
        .unwrap()
        .set_len(storage::OPEN_LIMIT + 1)
        .unwrap();
    for preview in [false, true] {
        let mut paths = vec![missing.clone()];
        if preview {
            paths.push(log.clone());
        }
        let mut saved = inactive_file(crate::Document::default());
        saved.tabs[0].draft = Some("other".into());
        let app = Fixture::with_launch(cx, saved, paths);
        assert_eq!(app.text(cx), "draft");
        cx.update_window(app.window.into(), |_, w, cx| {
            let s = app.view.read(cx);
            assert_eq!(s.layout.active, 1);
            assert_eq!(s.tabs.len(), 2);
            assert!(s.layout.recent.is_empty());
            assert_eq!(s.previewer.browser_focused(w, cx), preview);
            assert_eq!(s.tabs[1].editor.focus_handle(cx).is_focused(w), !preview);
        })
        .unwrap();
    }
}

#[gpui_kit::test]
fn opening_and_closing_under_a_live_tab_filter_never_redirects_typing(cx: &mut TestAppContext) {
    use gpui_kit::test::TestWindowExt;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("agenda.txt");
    fs::write(&path, "original").unwrap();
    let app = Fixture::new(cx, "draft");
    app.shortcut(cx, "p");
    app.input(cx, "agen");
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| s.open(vec![path], w, cx));
    })
    .unwrap();
    cx.run_until_parked();
    app.render(cx);
    assert_eq!(app.text(cx), "original");
    app.input(cx, "da");
    cx.update_window(app.window.into(), |_, w, cx| {
        assert_eq!(w.find("tab-filter").value(), Some("agenda"));
        let id = app.view.read(cx).tabs[1].id;
        assert!(w.find(("pick-tab", id)).bounds().size.width > gpui_kit::px(0.));
        app.view.update(cx, |s, cx| s.remove(1, w, cx));
    })
    .unwrap();
    app.render(cx);
    app.input(cx, ".txt");
    cx.update_window(app.window.into(), |_, w, _| {
        assert_eq!(w.find("tab-filter").value(), Some("agenda.txt"));
    })
    .unwrap();
    app.key(cx, "escape");
    assert_eq!(app.text(cx), "draft");
    app.input(cx, "!");
    assert_eq!(app.text(cx), "!draft");
}

fn delay_watch_registration(app: &Fixture, cx: &mut TestAppContext) -> async_channel::Sender<()> {
    let (tx, rx) = async_channel::bounded(1);
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            s.probe_tabs(crate::watch::Probe::AfterRegistration(rx), w, cx)
        })
    })
    .unwrap();
    tx
}

#[gpui_kit::test]
fn startup_rechecks_after_watch_registration_and_preserves_typed_edits(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("startup.txt");
    fs::write(&file, "original").unwrap();
    let doc = storage::read(&file).unwrap().0;
    let app = Fixture::with_tab(cx, doc, None);
    let ready = delay_watch_registration(&app, cx);
    fs::write(&file, "newer").unwrap();
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(500));
    cx.run_until_parked();
    assert_eq!(app.text(cx), "original");
    ready.try_send(()).unwrap();
    cx.run_until_parked();
    assert_eq!(app.text(cx), "newer");

    let ready = delay_watch_registration(&app, cx);
    app.input(cx, "my ");
    // A vanished file must not discard the local text, even if its read
    // was queued as a clean startup verification.
    fs::remove_file(&file).unwrap();
    ready.try_send(()).unwrap();
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(500));
    cx.run_until_parked();
    assert_eq!(app.text(cx), "my newer");
    cx.update(|cx| {
        let s = app.view.read(cx);
        assert!(s.tabs[0].dirty);
        assert!(s.tabs[0].baseline.is_none());
    });
}

#[gpui_kit::test]
fn startup_rechecks_deferred_tab_activated_before_registration(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("early.txt");
    fs::write(&file, "original").unwrap();
    let doc = storage::read(&file).unwrap().0;
    let app = Fixture::with_snapshot(cx, inactive_file(doc));
    let ready = delay_watch_registration(&app, cx);
    app.key(cx, "ctrl-tab");
    cx.run_until_parked();
    assert_eq!(app.text(cx), "original");

    fs::write(&file, "external").unwrap();
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(500));
    cx.run_until_parked();
    assert_eq!(app.text(cx), "original");
    ready.try_send(()).unwrap();
    cx.run_until_parked();
    assert_eq!(app.text(cx), "external");
    cx.update(|cx| {
        let s = app.view.read(cx);
        assert!(!s.tabs[0].dirty && !s.tabs[0].placeholder());
        assert_eq!(s.tabs[1].editor.read(cx).text().to_string(), "draft");
    });
}

#[gpui_kit::test]
fn startup_rechecks_deferred_read_still_in_flight_at_registration(cx: &mut TestAppContext) {
    use gpui_kit::EntityInputHandler;
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("early.txt");
    fs::write(&file, "original").unwrap();
    let mut doc = storage::read(&file).unwrap().0;
    doc.fingerprint = None;
    let app = Fixture::with_snapshot(cx, inactive_file(doc));
    let ready = delay_watch_registration(&app, cx);
    // Hold the UI callback after the disk read, across the registration signal.
    let query = cx
        .update_window(app.window.into(), |_, w, cx| {
            app.view.update(cx, |s, cx| {
                s.activate(0, w, cx);
                s.find(false, false, false, w, cx);
                let query = s.tabs[0].search.as_ref().unwrap().query_input();
                query.update(cx, |state, cx| {
                    state.replace_and_mark_text_in_range(None, "ni", Some(2..2), w, cx);
                });
                query
            })
        })
        .unwrap();
    cx.run_until_parked();
    fs::write(&file, "external").unwrap();
    ready.try_send(()).unwrap();
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(500));
    cx.run_until_parked();
    cx.update_window(app.window.into(), |_, w, cx| {
        let s = app.view.read(cx);
        assert!(s.tabs[0].awaiting_restore() && s.watch.reading(s.tabs[0].id));
        query.update(cx, |state, cx| {
            state.replace_text_in_range(None, "你", w, cx)
        });
    })
    .unwrap();
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(200));
    cx.run_until_parked();
    assert_eq!(app.text(cx), "external");
    cx.update(|cx| assert_eq!(query.read(cx).value().as_ref(), "你"));
}

#[gpui_kit::test]
fn deferred_reference_survives_reorder_checkpoint_activation_and_undo(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("deferred.txt");
    fs::write(&file, "original").unwrap();
    let doc = storage::read(&file).unwrap().0;
    let app = Fixture::with_snapshot(cx, inactive_file(doc.clone()));
    app.input(cx, "my ");
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(500));
    cx.run_until_parked();
    let editor = cx
        .update_window(app.window.into(), |_, w, cx| {
            app.view.update(cx, |s, cx| {
                let tab = &s.tabs[0];
                let editor = tab.editor.clone();
                assert!(tab.awaiting_restore() && tab.placeholder() && tab.baseline.is_none());
                assert_eq!(editor.read(cx).text().len(), 0);
                s.reorder_tab(tab.id, s.tabs[1].id, cx);
                assert_eq!(s.layout.active, 0);
                assert!(s.flush(cx));
                let saved = s.store.load().unwrap();
                assert_eq!(saved.tabs[0].draft.as_deref(), Some("my draft"));
                assert!(saved.tabs[1].draft.is_none());
                assert_eq!(saved.tabs[1].doc.fingerprint, doc.fingerprint);
                assert_eq!(saved.tabs[1].position, (0, 1));
                assert_eq!(saved.layout.views[1].selections, [(1..5, true)]);
                assert_eq!(saved.layout.views[1].scroll, (0., -120.));
                s.activate(1, w, cx);
                editor
            })
        })
        .unwrap();
    cx.run_until_parked();
    app.render(cx);
    assert_eq!(app.text(cx), "original");
    cx.update(|cx| {
        let s = app.view.read(cx);
        let tab = &s.tabs[1];
        assert!(!tab.placeholder() && !tab.dirty && tab.baseline.is_some());
        assert_eq!(tab.editor.entity_id(), editor.entity_id());
        assert_eq!(editor.read(cx).selections(), [(1..5, true)]);
    });
    app.input(cx, "X");
    app.key(cx, "ctrl-tab");
    app.shortcut(cx, "z");
    assert_eq!(app.text(cx), "draft");
    app.key(cx, "ctrl-tab");
    app.shortcut(cx, "z");
    assert_eq!(app.text(cx), "original");
}

#[gpui_kit::test]
fn activating_during_a_probe_loads_the_clean_body_once(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("pending.txt");
    fs::write(&file, "original").unwrap();
    let doc = storage::read(&file).unwrap().0;
    let app = Fixture::with_snapshot(cx, inactive_file(doc));
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            s.read_again(0, false, None, w, cx);
            assert!(s.watch.reading(s.tabs[0].id));
            s.activate(0, w, cx);
        });
    })
    .unwrap();
    cx.run_until_parked();
    app.render(cx);
    assert_eq!(app.text(cx), "original");
    cx.update(|cx| {
        let s = app.view.read(cx);
        assert_eq!(s.tabs[0].revision, 1);
        assert!(!s.watch.reading(s.tabs[0].id));
    });
}

fn batch_files(dir: &std::path::Path, count: usize) -> Vec<std::path::PathBuf> {
    (0..count)
        .map(|n| {
            let p = dir.join(format!("note-{n}.txt"));
            fs::write(&p, format!("document {n}")).unwrap();
            p.canonicalize().unwrap()
        })
        .collect()
}

#[gpui_kit::test]
fn prepared_open_and_reload_keep_unicode_encoding_and_editor(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("prepared.txt");
    let write = |line: &str| {
        let text = format!("{line}\n").repeat(4096);
        fs::write(&file, format!("\u{feff}{}", text.replace('\n', "\r\n"))).unwrap();
        text
    };
    let original = write("中文 🙂 first");
    let app = Fixture::with_tab(cx, crate::Document::default(), None);
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view
            .update(cx, |s, cx| s.open(vec![file.clone()], w, cx));
    })
    .unwrap();
    cx.run_until_parked();
    assert!(app.text(cx) == original);
    let editor = cx.update(|cx| app.view.read(cx).tabs[0].editor.entity_id());
    // The first recheck must not replace the buffer. An equal-sized rewrite
    // still changes its fingerprint and updates the same editor exactly once.
    for (revision, expected) in [(0, "中文 🙂 first"), (1, "中文 🙂 other")] {
        let expected = write(expected);
        cx.update_window(app.window.into(), |_, w, cx| {
            app.view
                .update(cx, |s, cx| s.read_again(0, false, None, w, cx));
        })
        .unwrap();
        cx.run_until_parked();
        assert!(app.text(cx) == expected);
        cx.update(|cx| {
            let s = app.view.read(cx);
            let tab = &s.tabs[0];
            assert_eq!(tab.editor.entity_id(), editor);
            assert_eq!(tab.revision, revision);
            assert_eq!(tab.doc.encoding, "UTF-8-BOM");
            assert_eq!(tab.doc.eol, "CRLF");
            assert!(!tab.dirty);
            assert!(tab.baseline.as_ref() == Some(tab.editor.read(cx).text()));
        });
    }
}

#[gpui_kit::test]
fn opening_many_files_updates_recent_once_in_last_use_order(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let paths = batch_files(dir.path(), 32);
    let app = Fixture::with_tab(cx, crate::Document::default(), None);
    let (id, scratch) = cx.update(|cx| {
        let s = app.view.read(cx);
        (s.next_id, s.next_scratch)
    });
    let mut request = paths.clone();
    request.extend([
        paths[12].clone(),
        dir.path().join("missing.txt"),
        paths[30].clone(),
        paths[12].clone(),
    ]);
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| s.open(request, w, cx));
    })
    .unwrap();
    cx.run_until_parked();
    cx.update(|cx| {
        let s = app.view.read(cx);
        assert!((1..=8).contains(&(s.next_id - id)));
        assert_eq!(s.next_scratch, scratch);
        assert_eq!(s.tabs.len(), 1);
        assert_eq!(s.tabs[0].id, id);
        assert!(s.layout.recent.is_empty());
    });
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(100));
    cx.run_until_parked();
    cx.update(|cx| {
        let s = app.view.read(cx);
        assert_eq!(s.layout.active, 12);
        assert_eq!(s.tabs.len(), 32);
        assert!(
            s.tabs
                .iter()
                .zip(&paths)
                .all(|(t, p)| t.doc.path.as_ref() == Some(p))
        );
        let expected =
            [12, 30, 31, 29, 28, 27, 26, 25, 24, 23, 22, 21, 20, 19, 18].map(|i| paths[i].clone());
        assert_eq!(s.layout.recent, expected);
    });
}

#[gpui_kit::test]
fn staged_open_yields_after_one_large_file_even_on_retry(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let paths = batch_files(dir.path(), 2);
    fs::write(&paths[0], "0123456789abcde\n".repeat(crate::LARGE / 16)).unwrap();
    let app = Fixture::with_tab(cx, crate::Document::default(), None);
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| s.open(paths, w, cx));
    })
    .unwrap();
    for attempt in 0..=2 {
        cx.run_until_parked();
        cx.update(|cx| {
            app.view.update(cx, |s, _| {
                assert_eq!(s.tabs.len(), 1);
                assert_eq!(s.next_id, 2 + attempt);
                if attempt != 2 {
                    s.layout.wrap = !s.layout.wrap;
                }
            });
        });
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(101));
    }
    cx.run_until_parked();
    cx.update(|cx| {
        let s = app.view.read(cx);
        assert_eq!(s.tabs.len(), 2);
        assert_eq!(s.tabs[0].editor.read(cx).text().len(), crate::LARGE);
        assert_eq!(s.layout.active, 1);
    });
}

#[gpui_kit::test]
fn staged_open_serializes_concurrent_batches_before_building_editors(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let paths = batch_files(dir.path(), 36);
    let app = Fixture::with_tab(cx, crate::Document::default(), None);
    let first = cx.update(|cx| app.view.read(cx).next_id);
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            for batch in paths.chunks(12) {
                s.open(batch.to_vec(), w, cx);
            }
        });
    })
    .unwrap();
    cx.run_until_parked();
    cx.update(|cx| {
        let s = app.view.read(cx);
        assert_eq!(s.tabs.len(), 1);
        assert!((1..=8).contains(&(s.next_id - first)));
    });
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(100));
    cx.run_until_parked();
    cx.update(|cx| {
        let s = app.view.read(cx);
        assert_eq!(s.tabs.len(), paths.len());
        assert_eq!(s.next_id - first, paths.len());
        assert!(paths.iter().all(|p| s.open_tab(p).is_some()));
    });
}

#[gpui_kit::test]
fn opening_in_turns_keeps_input_and_watch_events_until_commit(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let paths = batch_files(dir.path(), 12);
    let app = Fixture::with_tab(cx, crate::Document::default(), None);
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| s.open(paths.clone(), w, cx));
    })
    .unwrap();
    cx.run_until_parked();
    app.input(cx, "typed between turns");
    assert_eq!(app.text(cx), "typed between turns");
    fs::write(&paths[0], "newer").unwrap();
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            assert_eq!(s.tabs.len(), 1);
            s.simulate_watch_write(&paths[0], w, cx);
        });
    })
    .unwrap();
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(100));
    cx.run_until_parked();
    cx.update(|cx| {
        let s = app.view.read(cx);
        assert_eq!(s.tabs.len(), 13);
        assert_eq!(s.layout.active, 12);
        assert!(s.tabs[0].dirty);
        assert_eq!(
            s.tabs[0].editor.read(cx).text().to_string(),
            "typed between turns"
        );
        assert_eq!(s.tabs[1].editor.read(cx).text().to_string(), "newer");
    });
    assert_eq!(app.text(cx), "document 11");
}

#[gpui_kit::test]
fn staged_open_reuses_a_file_opened_and_edited_between_turns(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let paths = batch_files(dir.path(), 12);
    let app = Fixture::with_tab(cx, crate::Document::default(), None);
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| s.open(paths.clone(), w, cx));
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view
            .update(cx, |s, cx| s.open(vec![paths[0].clone()], w, cx));
    })
    .unwrap();
    cx.run_until_parked();
    app.render(cx);
    app.input(cx, "mine ");
    let first = cx.update(|cx| app.view.read(cx).tabs[0].id);
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(200));
    cx.run_until_parked();
    cx.update(|cx| {
        let s = app.view.read(cx);
        assert_eq!(s.tabs.len(), 12);
        assert_eq!(s.layout.active, 11);
        let tab = &s.tabs[0];
        assert_eq!(tab.id, first);
        assert!(tab.dirty);
        assert_eq!(tab.editor.read(cx).text().to_string(), "mine document 0");
    });
}

#[gpui_kit::test]
fn staged_open_waits_for_a_name_dialog_before_activating(cx: &mut TestAppContext) {
    use crate::tree_actions::Operation;
    use gpui_kit::component::WindowExt;
    let dir = tempfile::tempdir().unwrap();
    let paths = batch_files(dir.path(), 12);
    let app = Fixture::new(cx, "draft");
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| s.open(paths.clone(), w, cx));
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            s.name_dialog(Operation::NewFile, dir.path().to_owned(), "New File", w, cx);
        });
    })
    .unwrap();
    app.render(cx);
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(250));
    cx.run_until_parked();
    cx.update_window(app.window.into(), |_, w, cx| {
        assert!(w.has_active_dialog(cx));
        let s = app.view.read(cx);
        assert_eq!(s.tabs.len(), 1);
        assert!(s.layout.recent.is_empty());
        w.close_dialog(cx);
    })
    .unwrap();
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(200));
    cx.run_until_parked();
    assert_eq!(app.text(cx), "document 11");
    cx.update(|cx| {
        let s = app.view.read(cx);
        assert_eq!(s.tabs.len(), 13);
        assert_eq!(s.tabs[0].editor.read(cx).text().to_string(), "draft");
    });
}

#[gpui_kit::test]
fn staged_open_waits_for_ime_and_remembers_a_save_alias_across_retry(cx: &mut TestAppContext) {
    use gpui_kit::EntityInputHandler;
    let dir = tempfile::tempdir().unwrap();
    let paths = batch_files(dir.path(), 12);
    let alias = dir.path().join("saving.txt");
    fs::hard_link(&paths[0], &alias).unwrap();
    let app = Fixture::with_tab(cx, crate::Document::default(), None);
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| s.open(paths.clone(), w, cx));
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            assert_eq!(s.tabs.len(), 1);
            s.pending_save = Some(alias);
            s.tabs[0].editor.update(cx, |e, cx| {
                e.replace_and_mark_text_in_range(None, "zhong", Some(5..5), w, cx);
            });
        });
    })
    .unwrap();
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(150));
    cx.run_until_parked();
    fs::write(&paths[1], "changed during retry").unwrap();
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            assert!(s.composing(cx));
            assert_eq!(s.tabs.len(), 1);
            assert!(s.layout.recent.is_empty());
            s.pending_save = None;
            s.tabs[0]
                .editor
                .update(cx, |e, cx| e.replace_text_in_range(None, "中", w, cx));
        });
    })
    .unwrap();
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(200));
    cx.run_until_parked();
    cx.update(|cx| {
        let s = app.view.read(cx);
        assert_eq!(s.tabs.len(), 12);
        assert_eq!(s.tabs[0].editor.read(cx).text().to_string(), "中");
        assert!(s.open_tab(&paths[0]).is_none());
        assert!(!s.layout.recent.contains(&paths[0]));
        assert_eq!(
            s.tabs[1].editor.read(cx).text().to_string(),
            "changed during retry"
        );
    });
}

#[gpui_kit::test]
fn recent_open_keeps_an_entry_when_save_starts_during_read(cx: &mut TestAppContext) {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().canonicalize().unwrap().join("recent.txt");
    fs::write(&file, "disk").unwrap();
    let app = Fixture::new(cx, "draft");
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            s.remember(&file, cx);
            s.open_recent(file.clone(), w, cx);
            s.pending_save = Some(file.clone());
        });
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(app.text(cx), "draft");
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            assert_eq!(s.layout.recent, std::slice::from_ref(&file));
            assert!(s.notice.is_some());
            s.pending_save = None;
            s.open_recent(file.clone(), w, cx);
        });
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(app.text(cx), "disk");
}

#[gpui_kit::test]
fn open_checks_a_save_started_after_dispatch_including_its_hard_links(cx: &mut TestAppContext) {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let target = root.join("target.txt");
    let alias = root.join("alias.txt");
    let other = root.join("other.txt");
    fs::write(&target, "before").unwrap();
    fs::hard_link(&target, &alias).unwrap();
    fs::write(&other, "other").unwrap();
    let app = Fixture::new(cx, "draft");
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            s.open(vec![alias.clone(), other.clone()], w, cx);
            // Hold this reservation across both worker callbacks.
            s.pending_save = Some(target);
        });
    })
    .unwrap();
    cx.run_until_parked();
    cx.update(|cx| {
        let s = app.view.read(cx);
        assert_eq!(s.tabs.len(), 2);
        assert!(s.open_tab(&alias).is_none());
        assert_eq!(s.open_tab(&other), Some(s.layout.active));
    });
}

#[gpui_kit::test]
fn open_rechecks_directory_aliases_when_a_draft_arrives_during_the_read(cx: &mut TestAppContext) {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("source");
    fs::create_dir(&source).unwrap();
    permissions::link_destination(tmp.path());
    let file = source.join("same.txt");
    let alias = tmp.path().join("destination").join("same.txt");
    fs::write(&file, "disk").unwrap();
    let mut doc = storage::read(&file).unwrap().0;
    doc.path = Some(alias);
    let app = Fixture::new(cx, "first");
    let mut id = None;
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            s.open(vec![file], w, cx);
            s.append(doc, "keep me".into(), true, None, w, cx);
            id = Some(s.tabs[1].id);
        });
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(app.text(cx), "keep me");
    cx.update(|cx| {
        let s = app.view.read(cx);
        assert_eq!(s.tabs.len(), 2);
        assert_eq!(Some(s.tabs[s.layout.active].id), id);
        assert!(s.tabs[s.layout.active].dirty);
    });
}

#[gpui_kit::test]
fn repeated_open_paths_keep_first_tab_order_and_last_activation(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("A.txt");
    let b = dir.path().join("B.txt");
    fs::write(&a, "A").unwrap();
    fs::write(&b, "B").unwrap();
    let app = Fixture::new(cx, "draft");
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            s.open(vec![a.clone(), b.clone(), b, a], w, cx);
        });
    })
    .unwrap();
    cx.run_until_parked();
    cx.update(|cx| {
        let s = app.view.read(cx);
        assert_eq!(s.tabs.len(), 3);
        assert_eq!(s.layout.active, 1);
        assert_eq!(s.tabs[1].name(), "A.txt");
        assert_eq!(s.tabs[2].name(), "B.txt");
    });
}

#[gpui_kit::test]
fn deferred_probe_updates_changed_bytes_without_stealing_focus(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("deferred.txt");
    fs::write(&file, "original").unwrap();
    let doc = storage::read(&file).unwrap().0;
    fs::write(&file, "external").unwrap();
    let app = Fixture::with_snapshot(cx, inactive_file(doc.clone()));
    cx.update(|cx| assert!(app.view.read(cx).tabs[0].awaiting_restore()));
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(500));
    cx.run_until_parked();
    app.input(cx, "my ");
    assert_eq!(app.text(cx), "my draft");
    fs::remove_file(&file).unwrap();
    cx.update(|cx| {
        app.view.update(cx, |s, cx| {
            let tab = &s.tabs[0];
            assert!(!tab.placeholder() && !tab.dirty);
            assert_eq!(tab.editor.read(cx).text().to_string(), "external");
            assert_ne!(tab.doc.fingerprint, doc.fingerprint);
            assert_eq!(tab.editor.read(cx).selected_range(), 0..0);
            assert!(s.flush(cx));
            let saved = s.store.load().unwrap();
            assert_eq!(saved.tabs[0].draft.as_deref(), Some("external"));
        });
    });
}

#[gpui_kit::test]
fn deferred_missing_file_never_becomes_an_empty_draft(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("offline.txt");
    fs::write(&file, "original").unwrap();
    let doc = storage::read(&file).unwrap().0;
    fs::remove_file(&file).unwrap();
    let app = Fixture::with_snapshot(cx, inactive_file(doc));
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(500));
    cx.run_until_parked();
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            assert!(s.tabs[0].awaiting_restore());
            assert!(s.flush(cx));
            assert!(s.store.load().unwrap().tabs[0].draft.is_none());
            s.activate(0, w, cx);
            s.set_eol("CRLF", w, cx);
            s.save(0, true, false, w, cx);
            assert!(!s.native_dialog && !s.tabs[0].dirty);
        });
    })
    .unwrap();
    cx.run_until_parked();
    app.render(cx);
    app.input(cx, "blocked");
    assert_eq!(app.text(cx), "");
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            assert!(!s.tabs[0].awaiting_restore() && s.tabs[0].placeholder());
            assert!(s.tabs[0].doc.fingerprint.is_none());
            assert!(s.snapshot(cx).tabs[0].draft.is_none());
            fs::write(&file, "returned").unwrap();
            s.reload(None, w, cx);
        });
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(app.text(cx), "returned");
    assert_eq!(app.selections(cx), vec![0..0]);
}

#[gpui_kit::test]
fn deferred_oversize_keeps_the_warning_until_retry(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("large.txt");
    fs::write(&path, "original").unwrap();
    let doc = storage::read(&path).unwrap().0;
    fs::File::create(&path)
        .unwrap()
        .set_len(storage::OPEN_LIMIT + 1)
        .unwrap();
    let app = Fixture::with_snapshot(cx, inactive_file(doc));
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| s.activate(0, w, cx));
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            s.activate(1, w, cx);
            s.activate(0, w, cx);
            assert!(s.tabs[0].doc.over_open_limit && s.tabs[0].placeholder());
            assert!(s.snapshot(cx).tabs[0].draft.is_none());
            fs::write(&path, "small").unwrap();
            s.reload(None, w, cx);
        });
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(app.text(cx), "small");
    cx.update(|cx| assert!(!app.view.read(cx).tabs[0].doc.over_open_limit));
}

#[gpui_kit::test]
fn background_reload_does_not_make_a_placeholder_dirty_during_unrelated_ime(
    cx: &mut TestAppContext,
) {
    use gpui_kit::EntityInputHandler;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("encoding.txt");
    fs::write(&path, "café").unwrap();
    let app = Fixture::with_snapshot(cx, inactive_file(storage::read(&path).unwrap().0));
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            s.activate(0, w, cx);
            s.reload(Some("Windows-1252"), w, cx);
            s.activate(1, w, cx);
            s.tabs[1].editor.update(cx, |state, cx| {
                state.replace_and_mark_text_in_range(None, "wen", Some(3..3), w, cx);
            });
        });
    })
    .unwrap();
    cx.run_until_parked();
    cx.update(|cx| {
        let s = app.view.read(cx);
        assert_eq!(s.layout.active, 1);
        assert!(s.tabs[1].editor.read(cx).is_composing());
        assert_eq!(s.tabs[0].editor.read(cx).text().to_string(), "cafÃ©");
        assert!(!s.tabs[0].dirty);
        assert!(s.snapshot(cx).tabs[0].draft.is_none());
    });
}

#[gpui_kit::test]
fn deferred_read_waits_for_find_ime_and_honors_explicit_encoding(cx: &mut TestAppContext) {
    use gpui_kit::EntityInputHandler;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("encoding.txt");
    fs::write(&path, "café").unwrap();
    let doc = storage::read(&path).unwrap().0;
    let app = Fixture::with_snapshot(cx, inactive_file(doc));
    let query = cx
        .update_window(app.window.into(), |_, w, cx| {
            app.view.update(cx, |s, cx| {
                s.activate(0, w, cx);
                s.reload(Some("Windows-1252"), w, cx);
                // A watcher event arrives before the chosen decoder completes.
                s.read_again(0, false, None, w, cx);
                s.find(false, false, false, w, cx);
                let query = s.tabs[0].search.as_ref().unwrap().query_input();
                query.update(cx, |state, cx| {
                    state.replace_and_mark_text_in_range(None, "zhong", Some(5..5), w, cx);
                });
                query
            })
        })
        .unwrap();
    cx.run_until_parked();
    cx.update_window(app.window.into(), |_, w, cx| {
        let s = app.view.read(cx);
        assert!(s.tabs[0].awaiting_restore() && s.composing(cx));
        assert!(s.snapshot(cx).tabs[0].draft.is_none());
        query.update(cx, |state, cx| {
            state.replace_text_in_range(None, "中", w, cx)
        });
    })
    .unwrap();
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(200));
    cx.run_until_parked();
    assert_eq!(app.text(cx), "cafÃ©");
    cx.update(|cx| {
        let s = app.view.read(cx);
        assert!(!s.tabs[0].dirty && !s.watch.reading(s.tabs[0].id));
        assert_eq!(query.read(cx).value().as_ref(), "中");
    });
}

#[gpui_kit::test]
fn deferred_reopen_keeps_manual_encoding_and_ignores_closed_targets(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("ambiguous.txt");
    fs::write(&file, "café").unwrap();
    let doc = storage::read_as(&file, Some("Windows-1252")).unwrap().0;
    let app = Fixture::with_snapshot(cx, inactive_file(doc.clone()));
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view
            .update(cx, |s, cx| s.open_recent(file.clone(), w, cx));
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(app.text(cx), "cafÃ©");
    cx.update(|cx| assert_eq!(app.view.read(cx).tabs.len(), 2));
    let other = Fixture::with_snapshot(cx, inactive_file(doc));
    cx.update_window(other.window.into(), |_, w, cx| {
        other.view.update(cx, |s, cx| {
            s.read_again(0, false, None, w, cx);
            s.request_close(0, w, cx);
        });
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(other.text(cx), "draft");
    cx.update(|cx| assert_eq!(other.view.read(cx).tabs.len(), 1));
}

#[gpui_kit::test]
fn save_race_explicit_reload_failure_only_protects_changed_bytes(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("reload.txt");
    fs::write(&file, "visible").unwrap();
    let app = Fixture::with_tab(cx, storage::read(&file).unwrap().0, None);
    let reload = |cx: &mut TestAppContext, encoding| {
        cx.update_window(app.window.into(), |_, w, cx| {
            app.view.update(cx, |s, cx| s.reload(encoding, w, cx));
        })
        .unwrap();
        cx.run_until_parked();
    };
    // A bad decoder choice does not invalidate identical original bytes.
    reload(cx, Some("UTF-16 LE"));
    cx.update(|cx| {
        let s = app.view.read(cx);
        assert!(s.notice.is_some());
        assert!(!s.tabs[0].dirty && s.tabs[0].baseline.is_some());
    });
    // An unreadable external replacement can beat a watch event.
    fs::write(&file, [b'x', 0, 1]).unwrap();
    reload(cx, None);
    assert_eq!(app.text(cx), "visible");
    cx.update(|cx| {
        app.view.update(cx, |s, cx| {
            assert!(s.flush(cx));
            let saved = s.store.load().unwrap();
            assert_eq!(saved.tabs[0].draft.as_deref(), Some("visible"));
            assert!(s.tabs[0].dirty && s.tabs[0].baseline.is_none());
        });
    });
}

#[gpui_kit::test]
fn save_race_blocked_close_checkpoints_a_missing_file_after_ime(cx: &mut TestAppContext) {
    use gpui_kit::EntityInputHandler;
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("missing.txt");
    fs::write(&file, "visible").unwrap();
    let app = Fixture::with_tab(cx, storage::read(&file).unwrap().0, None);
    app.shortcut(cx, "f");
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(1));
    cx.run_until_parked();
    fs::remove_file(&file).unwrap();
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            let query = s.tabs[0].search.as_ref().unwrap().query_input();
            query.update(cx, |state, cx| {
                state.replace_and_mark_text_in_range(None, "zhong", Some(5..5), w, cx);
            });
            s.request_close(0, w, cx);
            assert!(s.tabs[0].pending_close.is_some() && !s.native_dialog);
            query.update(cx, |state, cx| {
                state.replace_text_in_range(None, "中", w, cx)
            });
        });
    })
    .unwrap();
    cx.run_until_parked();
    cx.update(|cx| {
        let s = app.view.read(cx);
        assert!(s.tabs[0].dirty && s.tabs[0].pending_close.is_none() && !s.native_dialog);
    });
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(1));
    cx.run_until_parked();
    cx.update(|cx| {
        let s = app.view.read(cx);
        let saved = s.store.load().unwrap();
        assert_eq!(saved.tabs[0].draft.as_deref(), Some("visible"));
    });
}

#[gpui_kit::test]
fn save_race_close_keeps_the_only_copy_after_a_late_truncation(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("closing.txt");
    fs::write(&path, "before").unwrap();
    let app = Fixture::with_tab(cx, storage::read(&path).unwrap().0, Some("mine".into()));
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| s.save(0, false, true, w, cx));
    })
    .unwrap();
    // Stop between the background rename and the UI completion callback.
    while fs::read(&path).unwrap() == b"before" {
        assert!(cx.executor().tick());
    }
    assert_eq!(fs::read(&path).unwrap(), b"mine");
    assert!(cx.update(|cx| app.view.read(cx).tabs[0].saving));
    fs::write(&path, "").unwrap();
    cx.run_until_parked();
    assert_eq!(app.text(cx), "mine");
    cx.update(|cx| {
        let s = app.view.read(cx);
        assert!(!s.tabs[0].saving && s.tabs[0].dirty);
        assert_eq!(
            s.snapshot(cx).tabs[0].draft.as_ref().unwrap().to_string(),
            "mine"
        );
        assert!(s.notice.is_some());
    });
}

#[gpui_kit::test]
fn save_race_all_waits_for_an_unrelated_native_dialog(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let first = dir.path().join("first.txt");
    let next = dir.path().join("next.txt");
    fs::write(&first, "before").unwrap();
    fs::write(&next, "before").unwrap();
    let app = Fixture::with_tab(cx, storage::read(&first).unwrap().0, Some("first".into()));
    let (send, receive) = async_channel::bounded(1);
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            s.append(
                storage::read(&next).unwrap().0,
                "next".into(),
                true,
                None,
                w,
                cx,
            );
            s.save_all(w, cx);
            assert!(s.tabs[0].saving);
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
    assert_eq!(fs::read(&first).unwrap(), b"first");
    assert_eq!(fs::read(&next).unwrap(), b"before");
    send.try_send(()).unwrap();
    cx.run_until_parked();
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(200));
    cx.run_until_parked();
    assert_eq!(fs::read(&next).unwrap(), b"next");
    cx.update(|cx| assert!(app.view.read(cx).tabs.iter().all(|t| !t.dirty && !t.saving)));
}

#[gpui_kit::test]
fn save_race_explicit_reload_cannot_be_cancelled_by_a_save(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("reload.txt");
    fs::write(&file, "café").unwrap();
    let app = Fixture::with_tab(cx, storage::read(&file).unwrap().0, Some("discard".into()));
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            // After discard confirmation, before the reader returns to the UI.
            s.read_again(0, true, Some("Windows-1252"), w, cx);
            s.save_all(w, cx);
            s.save(0, false, false, w, cx);
            s.save(0, true, false, w, cx);
            s.save(0, false, true, w, cx);
            assert!(s.watch.reading(s.tabs[0].id));
            assert!(s.pending_save.is_none() && !s.native_dialog && !s.tabs[0].saving);
        });
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(fs::read(&file).unwrap(), "café".as_bytes());
    assert_eq!(app.text(cx), "cafÃ©");
    cx.update(|cx| assert!(!app.view.read(cx).tabs[0].dirty));
}

#[gpui_kit::test]
fn save_race_all_cannot_revive_a_discard_after_failed_reload(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let first = dir.path().join("first.txt");
    let later = dir.path().join("later.txt");
    fs::write(&first, "one").unwrap();
    fs::write(&later, "two").unwrap();
    let app = Fixture::with_tab(cx, storage::read(&first).unwrap().0, Some("first".into()));
    let (send, receive) = async_channel::bounded(1);
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            s.append(
                storage::read(&later).unwrap().0,
                "discard".into(),
                true,
                None,
                w,
                cx,
            );
            s.activate(1, w, cx);
            s.save_all(w, cx);
            // Keep the queue waiting until the user accepts the discard.
            s.await_discard(
                1,
                MessageDialogResult::Yes,
                async move { receive.recv().await.unwrap() },
                w,
                cx,
                |s, i, _, w, cx| s.read_again(i, true, Some("UTF-16 LE"), w, cx),
            );
        });
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(fs::read(&first).unwrap(), b"first");
    send.try_send(MessageDialogResult::Yes).unwrap();
    cx.run_until_parked();
    cx.update(|cx| {
        let s = app.view.read(cx);
        let notice = s.notice.as_deref().unwrap();
        assert!(notice.contains("Read failed") || notice.contains("读取失败"));
    });
    // Three bytes cannot decode as UTF-16. The draft is still recoverable
    // and the original fingerprint still matches, but the old save is void.
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(200));
    cx.run_until_parked();
    assert_eq!(fs::read(&later).unwrap(), b"two");
    assert_eq!(app.text(cx), "discard");
    cx.update(|cx| {
        let s = app.view.read(cx);
        assert!(s.tabs[1].dirty && !s.tabs[1].saving && !s.watch.reading(s.tabs[1].id));
        assert!(s.snapshot(cx).tabs[1].draft.is_some());
    });
    // The user can still deliberately save the retained draft.
    app.shortcut(cx, "s");
    assert_eq!(fs::read(&later).unwrap(), b"discard");
}

#[gpui_kit::test]
fn save_race_all_cannot_revive_an_ime_interrupted_discard(cx: &mut TestAppContext) {
    use gpui_kit::EntityInputHandler;
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("reload.txt");
    fs::write(&file, "before").unwrap();
    let app = Fixture::with_tab(cx, storage::read(&file).unwrap().0, Some("draft".into()));
    let (send, receive) = async_channel::bounded(1);
    let query = cx
        .update_window(app.window.into(), |_, w, cx| {
            app.view.update(cx, |s, cx| {
                s.find(false, false, false, w, cx);
                let query = s.tabs[0].search.as_ref().unwrap().query_input();
                let queue = super::Batch::Save([(s.tabs[0].id, s.tabs[0].save_revision())].into());
                s.await_discard(
                    0,
                    MessageDialogResult::No,
                    async move { receive.recv().await.unwrap() },
                    w,
                    cx,
                    |_, _, _, _, _| panic!("must not close a composing editor"),
                );
                s.run_batch(queue, w, cx);
                query.update(cx, |q, cx| {
                    q.replace_and_mark_text_in_range(None, "wen", Some(3..3), w, cx);
                });
                query
            })
        })
        .unwrap();
    send.try_send(MessageDialogResult::No).unwrap();
    cx.run_until_parked();
    cx.update_window(app.window.into(), |_, w, cx| {
        let s = app.view.read(cx);
        assert!(s.composing(cx) && !s.native_dialog && !s.watch.reading(s.tabs[0].id));
        query.update(cx, |q, cx| q.replace_text_in_range(None, "文", w, cx));
    })
    .unwrap();
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(200));
    cx.run_until_parked();
    assert_eq!(fs::read(file).unwrap(), b"before");
    assert_eq!(app.text(cx), "draft");
    cx.update(|cx| assert!(app.view.read(cx).tabs[0].dirty));
}

#[gpui_kit::test]
fn save_race_all_stops_before_a_newer_queued_revision(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let first = dir.path().join("first.txt");
    let later = dir.path().join("later.txt");
    fs::write(&first, "one").unwrap();
    fs::write(&later, "two").unwrap();
    let app = Fixture::with_tab(
        cx,
        storage::read(&first).unwrap().0,
        Some("first draft".into()),
    );
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            s.append(
                storage::read(&later).unwrap().0,
                "second draft".into(),
                true,
                None,
                w,
                cx,
            );
            s.activate(1, w, cx);
            s.save_all(w, cx);
            assert!(s.tabs[0].saving);
            s.tabs[1].editor.update(cx, |e, cx| e.insert("new ", w, cx));
        });
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(fs::read(&first).unwrap(), b"first draft");
    assert_eq!(fs::read(&later).unwrap(), b"two");
    assert_eq!(app.text(cx), "new second draft");
    cx.update(|cx| {
        let s = app.view.read(cx);
        assert!(!s.tabs[0].dirty && s.tabs[1].dirty);
        assert!(
            s.notice
                .as_ref()
                .unwrap()
                .contains(&crate::menus::display_path(&later.canonicalize().unwrap()))
        );
    });
}

#[cfg(windows)]
#[gpui_kit::test]
fn save_race_missing_windows_path_already_owned_by_another_tab(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("missing.txt");
    let original = storage::Document {
        path: Some(file.clone()),
        ..Default::default()
    };
    let app = Fixture::with_snapshot(cx, inactive_file(original));
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            let target = storage::SaveDestination::save_as(dir.path().join("MISSING.txt"));
            s.write_to(1, target, false, None, w, cx);
        });
    })
    .unwrap();
    cx.run_until_parked();
    assert!(!file.exists());
    cx.update(|cx| {
        let s = app.view.read(cx);
        assert!(s.tabs[1].dirty && s.tabs[1].doc.path.is_none());
        assert!(s.notice.is_some());
    });
}

#[gpui_kit::test]
fn open_in_a_watched_folder_rechecks_only_the_changed_resolved_path(cx: &mut TestAppContext) {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().canonicalize().unwrap();
    let existing = dir.join("existing.txt");
    let file = dir.join("target.txt");
    let sibling = dir.join("sibling.txt");
    fs::write(&existing, "already open").unwrap();
    fs::write(&file, "first").unwrap();
    fs::write(&sibling, "sibling").unwrap();
    let app = Fixture::with_tab(cx, storage::read(&existing).unwrap().0, None);
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            let opening = s.watch.begin_open();
            // Model an alias resolved by storage::read. The original request
            // and the canonical document have different names.
            let resolved =
                super::Opened::new(dir.join("alias.txt"), super::Loaded::from_disk(&file));
            let unchanged = super::Opened::read(sibling.clone(), &[]);
            fs::write(&file, "newer").unwrap();
            s.simulate_watch_write(&file, w, cx);
            let batch = super::CheckedOpen::prepare(
                vec![unchanged, resolved],
                std::slice::from_ref(&existing),
                &s.store,
            );
            s.accept_files(batch, Some(opening), w, cx);
            assert!(!s.watch.reading(s.tabs[0].id));
            assert!(!s.watch.reading(s.tabs[1].id));
            assert!(s.watch.reading(s.tabs[2].id));
        });
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(app.text(cx), "newer");
}

#[gpui_kit::test]
fn save_as_in_a_watched_folder_coalesces_events_for_the_reserved_name(cx: &mut TestAppContext) {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().canonicalize().unwrap();
    let source = dir.join("source.txt");
    let copy = dir.join("copy.txt");
    fs::write(&source, "source").unwrap();
    let app = Fixture::with_tab(cx, storage::read(&source).unwrap().0, Some("draft".into()));
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            let id = s.tabs[0].id;
            let picker = storage::SaveDestination::save_as(copy.clone());
            s.write_to(0, picker, false, None, w, cx);
            assert_eq!(s.tabs[0].doc.path.as_ref(), Some(&source));
            s.simulate_watch_write(&dir.join("unrelated.txt"), w, cx);
            assert!(!s.watch.take_recheck(id));
            s.simulate_watch_write(&copy, w, cx);
            s.simulate_watch_write(&copy, w, cx);
            assert!(!s.watch.reading(id));
            assert!(s.watch.take_recheck(id));
            assert!(!s.watch.take_recheck(id));
            s.simulate_watch_write(&copy, w, cx);
        });
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(fs::read(&source).unwrap(), b"source");
    assert_eq!(fs::read(&copy).unwrap(), b"draft");
    cx.update(|cx| {
        let s = app.view.read(cx);
        assert_eq!(s.tabs[0].doc.path.as_ref(), Some(&copy));
        assert!(!s.watch.reading(s.tabs[0].id) && !s.tabs[0].dirty);
    });
}

#[gpui_kit::test]
fn save_race_preflight_blocks_a_late_alias_but_allows_an_unrelated_open(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let original = root.join("original.txt");
    let alias = root.join("alias.txt");
    let other = root.join("other.txt");
    fs::write(&original, "old").unwrap();
    fs::hard_link(&original, &alias).unwrap();
    fs::write(&other, "other").unwrap();
    let doc = storage::read(&original).unwrap().0;
    let app = Fixture::with_tab(cx, doc, Some("draft".into()));
    let opened = super::Opened::batch(vec![alias.clone(), other.clone()], &[]);
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            s.save(0, false, false, w, cx);
            assert_eq!(s.pending_save.as_ref(), Some(&original));
            assert!(s.tabs[0].saving);
            // Model the worker's reservation recheck for already-read bytes.
            let opened = super::CheckedOpen::prepare(
                opened
                    .into_iter()
                    .map(|o| o.exclude(s.pending_save.as_slice()))
                    .collect(),
                std::slice::from_ref(&original),
                &s.store,
            );
            s.accept_files(opened, None, w, cx);
            assert_eq!(s.tabs.len(), 2);
            assert!(s.open_tab(&alias).is_none());
            assert_eq!(s.open_tab(&other), Some(1));
        });
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(fs::read(original).unwrap(), b"draft");
    assert_eq!(fs::read(alias).unwrap(), b"old");
    assert_eq!(app.text(cx), "other");
    cx.update(|cx| {
        let s = app.view.read(cx);
        assert!(s.pending_save.is_none() && !s.tabs[0].saving && !s.tabs[0].dirty);
    });
}

#[gpui_kit::test]
fn save_race_reserved_target_releases_confirmation_without_showing_it(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, "keep");
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            s.layout.locale = "en-US".into();
            let target = s.store.data_dir().join("legacy-backups");
            fs::create_dir_all(&target).unwrap();
            let picker = storage::SaveDestination::save_as(target.clone());
            s.write_to(0, picker, true, None, w, cx);
            assert!(s.native_dialog && s.tabs[0].saving);
            assert_eq!(s.pending_save.as_ref(), Some(&target));
        });
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(app.text(cx), "keep");
    cx.update(|cx| {
        let s = app.view.read(cx);
        assert!(!s.native_dialog && s.pending_save.is_none());
        assert!(s.tabs[0].dirty && !s.tabs[0].saving && s.tabs[0].doc.path.is_none());
        assert!(s.notice.as_deref().unwrap().contains("session recovery"));
    });
}

#[gpui_kit::test]
fn save_race_missing_entry_behind_a_directory_alias_stays_reserved(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source");
    fs::create_dir(&source).unwrap();
    permissions::link_destination(dir.path());
    let reserved = dir.path().join("destination").join("missing.txt");
    let target = source.join(if cfg!(windows) {
        "MISSING.txt"
    } else {
        "missing.txt"
    });
    let original = storage::Document {
        path: Some(reserved.clone()),
        ..Default::default()
    };
    let app = Fixture::with_snapshot(cx, inactive_file(original));
    app.shortcut(cx, "shift-s");
    cx.simulate_new_path_selection(|_| Some(target.clone()));
    cx.run_until_parked();
    assert!(!reserved.exists() && !target.exists());
    assert_eq!(app.text(cx), "draft");
    cx.update(|cx| {
        let s = app.view.read(cx);
        assert!(storage::same_entry(
            s.tabs[0].doc.path.as_ref().unwrap(),
            &target
        ));
        assert_eq!(s.tabs[0].doc.path.as_ref(), Some(&reserved));
        assert!(s.tabs[0].placeholder() && !s.tabs[0].dirty);
        assert!(s.tabs[1].dirty && s.tabs[1].doc.path.is_none());
        assert!(s.notice.is_some() && !s.native_dialog && s.pending_save.is_none());
    });

    // The same leaf in another directory is still a valid Save As target.
    let separate = dir.path().join("missing.txt");
    app.shortcut(cx, "shift-s");
    cx.simulate_new_path_selection(|_| Some(separate.clone()));
    cx.run_until_parked();
    assert_eq!(fs::read(&separate).unwrap(), b"draft");
    assert!(!reserved.exists() && !target.exists());
}

#[gpui_kit::test]
fn save_race_open_completion_waits_for_an_existing_dialog(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("late.txt");
    fs::write(&file, "incoming").unwrap();
    let app = Fixture::new(cx, "focused");
    let (send, receive) = async_channel::bounded(1);
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            s.open(vec![file.clone()], w, cx);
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
    assert_eq!(app.text(cx), "focused");
    fs::write(&file, "updated").unwrap();
    send.try_send(()).unwrap();
    cx.run_until_parked();
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(200));
    cx.run_until_parked();
    assert_eq!(app.text(cx), "updated");
}

#[gpui_kit::test]
fn save_race_drop_keeps_reservation_across_tree_operation_retries(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let reserved = root.join("reserved.txt");
    let other = root.join("other.txt");
    fs::write(&reserved, "saved and closed").unwrap();
    for already_busy in [true, false] {
        fs::write(&other, "before").unwrap();
        let app = Fixture::new(cx, "draft");
        cx.update_window(app.window.into(), |_, w, cx| {
            app.view.update(cx, |s, cx| {
                // A mixed drop finished classification after the save ended.
                // Either a tree operation is active or the read is superseded.
                s.file_action = already_busy;
                s.open_requested(
                    vec![reserved.clone(), other.clone()],
                    vec![reserved.clone()],
                    w,
                    cx,
                );
                if !already_busy {
                    s.file_epoch += 1;
                }
            });
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(app.text(cx), "draft");
        fs::write(&other, "after").unwrap();
        cx.update(|cx| app.view.update(cx, |s, _| s.file_action = false));
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(200));
        cx.run_until_parked();
        assert_eq!(app.text(cx), "after");
        cx.update(|cx| {
            let s = app.view.read(cx);
            assert_eq!(s.tabs.len(), 2);
            assert!(s.open_tab(&reserved).is_none());
            assert_eq!(s.open_tab(&other), Some(s.layout.active));
        });
    }
}

#[gpui_kit::test]
fn save_race_open_as_defers_during_ime_and_keeps_chosen_encoding(cx: &mut TestAppContext) {
    use gpui_kit::EntityInputHandler;
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("ambiguous.txt");
    fs::write(&file, "café").unwrap();
    let app = Fixture::new(cx, "draft");
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            s.open_as(file, "Windows-1252".into(), w, cx);
            s.tabs[0].editor.update(cx, |e, cx| {
                e.replace_and_mark_text_in_range(None, "zhong", Some(5..5), w, cx);
            });
        });
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(app.window.into(), |_, w, cx| {
        let s = app.view.read(cx);
        assert!(s.composing(cx));
        assert_eq!(s.tabs.len(), 1);
        let editor = s.tabs[0].editor.clone();
        editor.update(cx, |e, cx| e.replace_text_in_range(None, "中", w, cx));
    })
    .unwrap();
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(200));
    cx.run_until_parked();
    assert_eq!(app.text(cx), "cafÃ©");
    cx.update(|cx| {
        let s = app.view.read(cx);
        assert_eq!(
            s.snapshot(cx).tabs[0].draft.as_ref().unwrap().to_string(),
            "中draft"
        );
    });
}

#[gpui_kit::test]
fn editing_during_save_warns_and_keeps_the_tab_and_newer_draft(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("save.txt");
    fs::write(&file, "original").unwrap();
    let app = Fixture::with_tab(cx, storage::read(&file).unwrap().0, Some("earlier".into()));
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            s.layout.locale = "en-US".into();
            s.save(0, false, true, w, cx);
            assert!(s.tabs[0].saving);
            s.tabs[0].editor.update(cx, |e, cx| e.insert("new ", w, cx));
        });
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(fs::read_to_string(&file).unwrap(), "earlier");
    assert_eq!(app.text(cx), "new earlier");
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            assert!(s.tabs[0].dirty && !s.tabs[0].saving);
            assert!(
                s.notice
                    .as_ref()
                    .is_some_and(|m| m.contains("earlier version"))
            );
            let mut oversized = s.tabs[0].doc.clone();
            oversized.over_open_limit = true;
            let baseline = s.tabs[0].baseline.clone().unwrap();
            s.layout.locale = "zh-CN".into();
            assert!(!s.complete_write(0, oversized, baseline, 0, w, cx));
            let message = s.notice.as_ref().unwrap();
            assert!(message.contains("最新修改仍未保存") && message.contains("10 MiB"));
        });
    })
    .unwrap();
}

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
            s.write_to(
                0,
                storage::SaveDestination::save_as(copy.clone()),
                false,
                None,
                w,
                cx,
            );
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
            s.store.load().unwrap()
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

#[gpui_kit::test]
fn save_race_mixed_drop_checks_both_classification_and_read_reservations(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let first = root.join("A.txt");
    let second = root.join("B.txt");
    fs::write(&first, "now saved").unwrap();
    fs::write(&second, "previous B").unwrap();
    let app = Fixture::new(cx, "draft");
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            // The drop saw A before classification. B is reserved when the read
            // is scheduled, and its reservation is gone before UI delivery.
            s.pending_save = Some(second.clone());
            s.open_requested(vec![first.clone(), second], vec![first], w, cx);
            s.pending_save = None;
        })
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(app.text(cx), "draft");
    cx.update(|cx| assert_eq!(app.view.read(cx).tabs.len(), 1));
}

#[gpui_kit::test]
fn batch_close_respects_pins_added_while_saving(cx: &mut TestAppContext) {
    let home = tempfile::tempdir().unwrap();
    let file = home.path().join("note.txt");
    let first = home.path().join("first.txt");
    fs::write(&file, "b").unwrap();
    fs::write(&first, "before").unwrap();
    let app = Fixture::with_tab(cx, storage::read(&first).unwrap().0, Some("saved".into()));
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            let (doc, text) = storage::read(&file).unwrap();
            s.append(doc, text, false, None, w, cx);
            let id = s.tabs[1].id;
            // Resume after answering Yes for the first tab, then pin the second.
            let batch = super::Batch::Close(vec![id].into());
            s.save_next(0, false, true, Some(batch), w, cx);
            assert!(s.tabs[0].saving);
            s.pin(id, cx);
        })
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(fs::read(&first).unwrap(), b"saved");
    assert_eq!(app.text(cx), "b");
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            assert_eq!(s.tabs.len(), 1);
            assert!(s.tabs[0].tools.pinned);
            s.request_close(0, w, cx);
            assert!(s.tabs[0].pending_close.is_some());
        });
    })
    .unwrap();
    cx.run_until_parked();
    cx.update(|cx| {
        let s = app.view.read(cx);
        assert_eq!(s.tabs.len(), 1);
        assert!(s.tabs[0].doc.path.is_none());
    });
}

#[gpui_kit::test]
fn batch_close_keeps_the_saving_tab_if_it_becomes_pinned(cx: &mut TestAppContext) {
    let home = tempfile::tempdir().unwrap();
    let first = home.path().join("first.txt");
    fs::write(&first, "before").unwrap();
    let app = Fixture::with_tab(cx, storage::read(&first).unwrap().0, Some("saved".into()));
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            s.new_tab(w, cx);
            let rest = super::Batch::Close([s.tabs[1].id].into());
            s.save_next(0, false, true, Some(rest), w, cx);
            assert!(s.tabs[0].saving);
            s.pin(s.tabs[0].id, cx);
        })
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(fs::read(&first).unwrap(), b"saved");
    assert_eq!(app.text(cx), "saved");
    cx.update(|cx| {
        let s = app.view.read(cx);
        assert_eq!(s.tabs.len(), 1);
        assert!(s.tabs[0].tools.pinned && !s.tabs[0].dirty);
    });
}

#[gpui_kit::test]
fn new_draft_supersedes_pending_quick_open_with_or_without_position(cx: &mut TestAppContext) {
    use gpui_kit::Focusable;

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().canonicalize().unwrap().join("test.txt");
    fs::write(&path, "first\nsecond").unwrap();
    let app = Fixture::new(cx, "original");
    for line in [Some((2, 1)), None] {
        let new_id = cx
            .update_window(app.window.into(), |_, w, cx| {
                app.view.update(cx, |s, cx| {
                    s.open_quick_path(path.clone(), line, w, cx);
                    s.new_tab(w, cx);
                    s.tabs[s.layout.active].id
                })
            })
            .unwrap();
        cx.run_until_parked();
        app.render(cx);
        cx.update_window(app.window.into(), |_, w, cx| {
            let s = app.view.read(cx);
            let tab = &s.tabs[s.layout.active];
            assert_eq!(tab.id, new_id);
            assert!(tab.editor.focus_handle(cx).is_focused(w));
            assert!(s.open_tab(&path).is_none());
        })
        .unwrap();
    }
}

#[gpui_kit::test]
fn search_result_does_not_follow_a_tab_saved_under_a_different_path(cx: &mut TestAppContext) {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let a = root.join("a.txt");
    let b = root.join("b.txt");
    fs::write(&a, "abc\nneedle").unwrap();
    let app = Fixture::with_tab(cx, storage::read(&a).unwrap().0, None);
    app.shortcut(cx, "shift-f");
    app.input(cx, "needle");
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(300));
    cx.run_until_parked();
    app.render(cx);
    app.key(cx, "escape");
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            s.write_to(
                0,
                storage::SaveDestination::save_as(b.clone()),
                false,
                None,
                w,
                cx,
            );
        });
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(fs::read_to_string(&b).unwrap(), "abc\nneedle");
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| s.open(vec![a.clone()], w, cx));
    })
    .unwrap();
    cx.run_until_parked();
    app.render(cx);
    let active = |cx: &mut TestAppContext| {
        cx.update(|cx| {
            let s = app.view.read(cx);
            s.tabs[s.layout.active].doc.path.clone().unwrap()
        })
    };
    assert!(active(cx) == a);
    app.key(cx, "f4");
    cx.run_until_parked();
    assert_eq!(active(cx), a);
    cx.update(|cx| assert!(app.view.read(cx).notice.is_some()));
}

#[gpui_kit::test]
fn starting_find_supersedes_pending_quick_open(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().canonicalize().unwrap().join("late.txt");
    fs::write(&path, "first\nsecond").unwrap();
    let app = Fixture::new(cx, "original");
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            s.open_quick_path(path.clone(), Some((2, 1)), w, cx);
            s.find(false, false, false, w, cx);
        });
    })
    .unwrap();
    cx.run_until_parked();
    app.render(cx);
    app.input(cx, "KEY");
    assert_eq!(app.text(cx), "original");
    cx.update_window(app.window.into(), |_, w, cx| {
        let s = app.view.read(cx);
        assert!(s.open_tab(&path).is_none());
        let panel = s.tabs[0].search.as_ref().unwrap();
        assert!(panel.has_focus(w, cx));
        assert_eq!(panel.query_input().read(cx).value().as_ref(), "KEY");
    })
    .unwrap();
}

#[gpui_kit::test]
fn go_to_line_supersedes_pending_quick_open_without_a_position(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().canonicalize().unwrap().join("late.txt");
    fs::write(&path, "first\nsecond").unwrap();
    let app = Fixture::new(cx, "original");
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            s.open_quick_path(path.clone(), None, w, cx);
            s.go_to_line(w, cx);
        });
    })
    .unwrap();
    cx.run_until_parked();
    app.render(cx);
    app.input(cx, "42");
    assert_eq!(app.text(cx), "original");
    cx.update_window(app.window.into(), |_, w, cx| {
        let s = app.view.read(cx);
        assert!(s.open_tab(&path).is_none());
        assert!(s.tabs[0].search.as_ref().unwrap().has_focus(w, cx));
    })
    .unwrap();
}

#[gpui_kit::test]
fn refocusing_an_existing_input_cancels_navigation_with_or_without_ime(cx: &mut TestAppContext) {
    use gpui_kit::{EntityInputHandler, Focusable};

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().canonicalize().unwrap().join("late.txt");
    fs::write(&path, "first\nsecond").unwrap();
    let app = Fixture::new(cx, "original");
    app.shortcut(cx, "f");
    let query = cx.update(|cx| {
        app.view.read(cx).tabs[0]
            .search
            .as_ref()
            .unwrap()
            .query_input()
    });
    for composing in [false, true] {
        cx.update_window(app.window.into(), |_, w, cx| {
            app.view.update(cx, |s, cx| {
                s.open_quick_path(path.clone(), Some((2, 1)), w, cx);
                assert!(s.tabs[0].editor.focus_handle(cx).is_focused(w));
                query.focus_handle(cx).focus(w, cx);
                if composing {
                    query.update(cx, |state, cx| {
                        state.replace_and_mark_text_in_range(None, "wen", Some(3..3), w, cx);
                    });
                }
            });
        })
        .unwrap();
        cx.run_until_parked();
        if composing {
            cx.update_window(app.window.into(), |_, w, cx| {
                assert!(query.focus_handle(cx).is_focused(w));
                assert!(query.read(cx).is_composing());
                query.update(cx, |state, cx| {
                    state.replace_text_in_range(None, "文", w, cx)
                });
            })
            .unwrap();
            cx.executor()
                .advance_clock(std::time::Duration::from_millis(200));
            cx.run_until_parked();
        }
        cx.update_window(app.window.into(), |_, w, cx| {
            assert!(query.focus_handle(cx).is_focused(w));
            assert_eq!(
                query.read(cx).value().as_ref(),
                if composing { "文" } else { "" }
            );
            assert!(app.view.read(cx).open_tab(&path).is_none());
        })
        .unwrap();
    }
}

#[gpui_kit::test]
fn additional_selections_supersede_quick_open_even_with_the_same_primary(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, "one one");
    let path = app._home.path().canonicalize().unwrap().join("late.txt");
    fs::write(&path, "other").unwrap();
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            s.tabs[0]
                .editor
                .update(cx, |e, cx| e.set_selected_range(0..3, cx));
            s.open_quick_path(path, None, w, cx);
            s.occurrences(true, w, cx);
            assert_eq!(s.tabs[0].editor.read(cx).selected_range(), 0..3);
        });
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(app.selections(cx), vec![0..3, 4..7]);
    app.input(cx, "X");
    assert_eq!(app.text(cx), "X X");
    cx.update(|cx| assert_eq!(app.view.read(cx).tabs.len(), 1));
}

#[gpui_kit::test]
fn edit_menu_dismissal_does_not_cancel_open_path_at_cursor(cx: &mut TestAppContext) {
    use gpui_kit::test::TestWindowExt;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let source = root.join("log.txt");
    let target = root.join("child.rs");
    fs::write(&source, "child.rs:2:1").unwrap();
    fs::write(&target, "one\ntwo").unwrap();
    let app = Fixture::with_tab(cx, storage::read(&source).unwrap().0, None);
    cx.update_window(app.window.into(), |_, w, cx| {
        w.click("edit", cx);
        assert!(w.try_find("popup-menu").is_some());
    })
    .unwrap();
    // In plain text the last two enabled entries are Open Path and Bookmarks.
    for key in ["up", "up", "enter"] {
        app.key(cx, key);
    }
    cx.run_until_parked();
    assert_eq!(app.text(cx), "one\ntwo");
    assert_eq!(app.selections(cx), vec![4..4]);
}

#[gpui_kit::test]
fn save_as_invalidates_a_pending_relative_path_lookup_without_an_edit(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let old = root.join("old");
    fs::create_dir(&old).unwrap();
    let source = old.join("log.txt");
    let copy = root.join("log.txt");
    let target = old.join("child.rs");
    fs::write(&source, "child.rs").unwrap();
    fs::write(&copy, "child.rs").unwrap();
    fs::write(&target, "old target").unwrap();
    let app = Fixture::with_tab(cx, storage::read(&source).unwrap().0, None);
    let doc = storage::read(&copy).unwrap().0;
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            s.open_path_at_cursor(w, cx);
            let baseline = s.tabs[0].editor.read(cx).text().clone();
            let rev = s.tabs[0].revision;
            assert!(s.complete_write(0, doc, baseline, rev, w, cx));
            assert_eq!(s.tabs[0].revision, rev);
        });
    })
    .unwrap();
    cx.run_until_parked();
    cx.update(|cx| {
        let s = app.view.read(cx);
        assert!(s.open_tab(&target).is_none());
        assert_eq!(s.tabs[s.layout.active].doc.path.as_ref(), Some(&copy));
    });
}
