use super::*;
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::{path::Path, time::Duration};

pub(super) fn link_destination(root: &Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(root.join("source"), root.join("destination")).unwrap();
    // Junctions work without Developer Mode or symlink privileges. Both
    // names are constants relative to this test's private working directory.
    #[cfg(windows)]
    assert!(
        std::process::Command::new("powershell.exe")
            // GUI-subsystem test runners may have no console to inherit.
            .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
            .current_dir(root)
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "$ErrorActionPreference='Stop'; New-Item -ItemType Junction -Path destination -Target (Get-Item source).FullName | Out-Null",
            ])
            .status()
            .unwrap()
            .success()
    );
}

fn read_only(path: &Path) -> fs::Permissions {
    fs::write(path, "before").unwrap();
    let original = fs::metadata(path).unwrap().permissions();
    let mut locked = original.clone();
    locked.set_readonly(true);
    fs::set_permissions(path, locked).unwrap();
    original
}

fn answer(cx: &mut TestAppContext, label: &str) {
    cx.simulate_prompt_answer(label);
    cx.run_until_parked();
}

fn save_and_close(app: &Fixture, cx: &mut TestAppContext) {
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            s.layout.locale = "en-US".into();
            s.save(0, false, true, w, cx);
        });
    })
    .unwrap();
    cx.run_until_parked();
}

#[gpui_kit::test]
fn picker_reserves_before_resolution_and_releases_a_failed_selection(cx: &mut TestAppContext) {
    let tmp = tempfile::tempdir().unwrap();
    let requested = tmp.path().join("missing").join("copy.txt");
    let app = Fixture::new(cx, "keep");
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            let picker = storage::SaveDestination::save_as(requested.clone());
            s.write_to(0, picker, true, None, w, cx);
            // An unavailable parent used to fail synchronously on the UI
            // thread. Until the worker replies the unresolved name is held.
            assert!(s.native_dialog && s.tabs[0].saving);
            assert_eq!(s.pending_save.as_ref(), Some(&requested));
            s.show_dialog(w, cx, async {}, |_, (), _, _| panic!("nested prompt"));
        });
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(app.text(cx), "keep");
    cx.update(|cx| {
        let s = app.view.read(cx);
        assert!(!s.native_dialog && !s.tabs[0].saving && s.pending_save.is_none());
        assert!(s.tabs[0].dirty && s.tabs[0].doc.path.is_none());
        assert!(s.notice.as_deref().unwrap().contains("copy.txt"));
    });
}

#[gpui_kit::test]
fn picker_keeps_the_invoked_snapshot_when_an_open_and_an_edit_intervene(cx: &mut TestAppContext) {
    let tmp = tempfile::tempdir().unwrap();
    let requested = tmp.path().join("copy.txt");
    let resolved = tmp.path().canonicalize().unwrap().join("copy.txt");
    let app = Fixture::new(cx, "first");
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            let picker = storage::SaveDestination::save_as(requested.clone());
            s.write_to(0, picker, false, None, w, cx);
            assert!(s.native_dialog && s.tabs[0].saving);
            assert_eq!(s.pending_save.as_ref(), Some(&requested));
            s.open(vec![resolved.clone()], w, cx);
            s.tabs[0]
                .editor
                .update(cx, |e, cx| e.insert("later ", w, cx));
        });
    })
    .unwrap();
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_millis(250));
    cx.run_until_parked();
    assert_eq!(fs::read(&resolved).unwrap(), b"first");
    assert_eq!(app.text(cx), "later first");
    cx.update(|cx| {
        let s = app.view.read(cx);
        assert_eq!(s.tabs.len(), 1);
        let tab = &s.tabs[0];
        assert!(tab.dirty && !tab.saving && !s.native_dialog && s.pending_save.is_none());
        assert_eq!(tab.doc.path.as_ref(), Some(&resolved));
        assert_eq!(tab.baseline.as_ref().unwrap().to_string(), "first");
    });
}

#[gpui_kit::test]
fn keep_editing_and_cancelled_save_as_preserve_the_checkpoint(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("只读.txt");
    let original = read_only(&path);
    let doc = storage::read(&path).unwrap().0;
    let app = Fixture::with_tab(cx, doc.clone(), None);
    app.input(cx, "新");
    save_and_close(&app, cx);
    let (_, detail) = cx.pending_prompt().unwrap();
    assert!(detail.contains("只读.txt") && detail.contains("read-only"));
    cx.update(|cx| {
        app.view.update(cx, |s, cx| {
            assert!(s.native_dialog && !s.flush(cx));
            assert!(s.pending_save.is_none() && !s.tabs[0].saving);
        });
    });
    answer(cx, "Keep Editing");
    app.input(cx, "🙂");
    save_and_close(&app, cx);
    answer(cx, "Retry");
    answer(cx, "Save As");
    assert!(cx.did_prompt_for_new_path());
    cx.simulate_new_path_selection(|_| None);
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_millis(800));
    cx.run_until_parked();
    let checkpoint = cx.update(|cx| {
        app.view.update(cx, |s, cx| {
            assert!(!s.native_dialog && s.pending_save.is_none());
            let tab = &s.tabs[0];
            assert!(tab.dirty && !tab.saving);
            assert_eq!(tab.baseline.as_ref().unwrap().to_string(), "before");
            let saved = s.store.load().unwrap();
            assert_eq!(saved.tabs[0].doc.path, doc.path);
            assert_eq!(saved.tabs[0].doc.fingerprint, doc.fingerprint);
            assert_eq!(saved.tabs[0].draft.as_deref(), Some("新🙂before"));
            assert!(s.flush(cx));
            s.store.load().unwrap()
        })
    });
    assert_eq!(fs::read(&path).unwrap(), b"before");
    fs::set_permissions(&path, original).unwrap();
    let reopened = Fixture::with_snapshot(cx, checkpoint);
    assert_eq!(reopened.text(cx), "新🙂before");
    reopened.shortcut(cx, "s");
    assert_eq!(fs::read_to_string(path).unwrap(), "新🙂before");
}

#[gpui_kit::test]
fn save_as_writes_a_copy_and_only_then_switches_paths(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("原文.txt");
    let original = read_only(&path);
    let copy = dir.path().join("副本.txt");
    let app = Fixture::restore(
        cx,
        Layout {
            locale: "zh-CN".into(),
            ..Default::default()
        },
        storage::read(&path).unwrap().0,
        Some("副本".into()),
    );
    app.shortcut(cx, "s");
    assert!(cx.pending_prompt().unwrap().1.contains("写入权限"));
    answer(cx, "另存为");
    cx.simulate_new_path_selection(|_| Some(copy.clone()));
    cx.run_until_parked();
    assert_eq!(fs::read(&path).unwrap(), b"before");
    fs::set_permissions(&path, original).unwrap();
    let (written, body) = storage::read(&copy).unwrap();
    assert_eq!(body, "副本");
    cx.update(|cx| {
        let s = app.view.read(cx);
        assert_eq!(s.tabs[0].doc.path, written.path);
        assert_eq!(s.tabs[0].doc.fingerprint, written.fingerprint);
        assert!(!s.tabs[0].dirty && !s.tabs[0].saving && !s.native_dialog);
        assert!(s.snapshot(cx).tabs[0].draft.is_none());
    });
}

#[gpui_kit::test]
fn retry_rechecks_the_original_even_when_closing(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("original.txt");
    let original = read_only(&path);
    let doc = storage::read(&path).unwrap().0;
    let app = Fixture::with_tab(cx, doc.clone(), Some("mine".into()));
    save_and_close(&app, cx);
    fs::set_permissions(&path, original).unwrap();
    fs::write(&path, "external").unwrap();
    answer(cx, "Retry");
    assert_eq!(fs::read(&path).unwrap(), b"external");
    assert_eq!(app.text(cx), "mine");
    cx.update(|cx| {
        let s = app.view.read(cx);
        assert!(s.tabs[0].dirty && !s.tabs[0].saving && !s.native_dialog);
        assert_eq!(s.tabs[0].doc.fingerprint, doc.fingerprint);
        let notice = s.notice.as_ref().unwrap();
        assert!(
            notice.contains("Save failed")
                && notice.contains(&crate::menus::display_path(&path.canonicalize().unwrap()))
        );
    });
}

#[gpui_kit::test]
fn retry_of_failed_save_as_never_targets_the_source(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("original.txt");
    fs::write(&path, "original").unwrap();
    let copy = dir.path().join("new.txt");
    let original = read_only(&copy);
    let app = Fixture::restore(
        cx,
        Layout {
            locale: "en-US".into(),
            ..Default::default()
        },
        storage::read(&path).unwrap().0,
        Some("new".into()),
    );
    app.shortcut(cx, "shift-s");
    cx.simulate_new_path_selection(|_| Some(copy.clone()));
    cx.run_until_parked();
    assert!(cx.pending_prompt().unwrap().1.contains("new.txt"));
    fs::set_permissions(&copy, original).unwrap();
    fs::remove_file(&copy).unwrap();
    answer(cx, "Retry");
    assert_eq!(fs::read(&path).unwrap(), b"original");
    assert_eq!(fs::read(&copy).unwrap(), b"new");
    cx.update(|cx| {
        let s = app.view.read(cx);
        assert_eq!(s.tabs[0].doc.path, Some(copy.canonicalize().unwrap()));
        assert!(s.pending_save.is_none() && !s.tabs[0].dirty);
    });
}

#[gpui_kit::test]
fn retry_rejects_a_save_as_directory_redirected_to_the_source(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source");
    let destination = dir.path().join("destination");
    fs::create_dir(&source).unwrap();
    fs::create_dir(&destination).unwrap();
    let path = source.join("notes.txt");
    let copy = destination.join("notes.txt");
    fs::write(&path, "original").unwrap();
    let permissions = read_only(&copy);
    let doc = storage::read(&path).unwrap().0;
    let app = Fixture::with_tab(cx, doc.clone(), None);
    // The same redirect can occur between reserving an ordinary save and
    // its worker starting. Hold that preflight until the directory moves.
    let copy_doc = storage::read(&copy).unwrap().0;
    let mut original = storage::SaveDestination::Original(copy_doc.path.clone().unwrap());
    let reserved = crate::files::Reservation::new(&mut original, &copy_doc).unwrap();
    app.input(cx, "my ");
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            s.layout.locale = "en-US".into();
            s.save(0, true, true, w, cx);
        });
    })
    .unwrap();
    cx.simulate_new_path_selection(|_| Some(copy.clone()));
    cx.run_until_parked();
    assert!(cx.pending_prompt().unwrap().1.contains("read-only"));
    fs::set_permissions(&copy, permissions).unwrap();
    fs::remove_file(&copy).unwrap();
    fs::remove_dir(&destination).unwrap();
    link_destination(dir.path());
    assert_eq!(copy.canonicalize().unwrap(), path.canonicalize().unwrap());
    cx.update(|cx| {
        assert!(matches!(
            reserved.inspect(&copy_doc, &app.view.read(cx).store, &[]),
            Err(crate::files::Rejection::Storage(
                storage::SaveError::Failed(_)
            ))
        ));
    });
    answer(cx, "Retry");
    assert_eq!(fs::read(&path).unwrap(), b"original");
    assert_eq!(app.text(cx), "my original");
    cx.update(|cx| {
        app.view.update(cx, |s, cx| {
            assert!(s.pending_save.is_none() && !s.native_dialog);
            assert!(
                s.notice
                    .as_ref()
                    .unwrap()
                    .contains(&crate::menus::display_path(&copy))
            );
            let tab = &s.tabs[0];
            assert!(tab.dirty && !tab.saving);
            assert_eq!(tab.baseline.as_ref().unwrap().to_string(), "original");
            assert!(s.flush(cx));
            let saved = s.store.load().unwrap();
            assert_eq!(saved.tabs[0].doc.path, doc.path);
            assert_eq!(saved.tabs[0].doc.fingerprint, doc.fingerprint);
            assert_eq!(saved.tabs[0].draft.as_deref(), Some("my original"));
        });
    });
}

#[gpui_kit::test]
fn stale_retry_cannot_close_or_save_new_input(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("original.txt");
    let original = read_only(&path);
    let app = Fixture::with_tab(cx, storage::read(&path).unwrap().0, Some("draft".into()));
    save_and_close(&app, cx);
    app.input(cx, "later ");
    fs::set_permissions(&path, original).unwrap();
    answer(cx, "Retry");
    assert_eq!(fs::read(&path).unwrap(), b"before");
    assert_eq!(app.text(cx), "later draft");
    cx.update(|cx| {
        let s = app.view.read(cx);
        assert!(s.tabs[0].dirty && !s.tabs[0].saving && !s.native_dialog);
    });
}

#[gpui_kit::test]
fn save_all_names_the_read_only_target_when_a_dialog_blocks_the_prompt(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let child = dir.path().join("只读");
    fs::create_dir(&child).unwrap();
    let path = child.join("same.txt");
    let original = read_only(&path);
    let other = dir.path().join("same.txt");
    fs::write(&other, "other").unwrap();
    let app = Fixture::with_tab(cx, storage::read(&path).unwrap().0, Some("first".into()));
    let (send, receive) = async_channel::bounded(1);
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            s.layout.locale = "zh-CN".into();
            s.append(
                storage::read(&other).unwrap().0,
                "second".into(),
                true,
                None,
                w,
                cx,
            );
            s.activate(1, w, cx);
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
    fs::set_permissions(&path, original).unwrap();
    cx.update(|cx| {
        let s = app.view.read(cx);
        assert!(s.native_dialog && s.pending_save.is_none());
        assert!(s.tabs.iter().all(|t| t.dirty && !t.saving));
        let notice = s.notice.as_ref().unwrap();
        assert!(
            notice.contains("写入权限")
                && notice.contains(&crate::menus::display_path(&path.canonicalize().unwrap()))
        );
        assert!(!notice.contains(&crate::menus::display_path(&other.canonicalize().unwrap())));
    });
    send.try_send(()).unwrap();
    cx.run_until_parked();
    assert_eq!(fs::read(path).unwrap(), b"before");
    assert_eq!(fs::read(other).unwrap(), b"other");
}

#[gpui_kit::test]
fn save_all_stops_on_keep_and_resumes_after_successful_retry(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("first.txt");
    let original = read_only(&path);
    let later = dir.path().join("later.txt");
    fs::write(&later, "later").unwrap();
    let app = Fixture::with_tab(cx, storage::read(&path).unwrap().0, Some("first".into()));
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            s.layout.locale = "zh-CN".into();
            s.append(
                storage::read(&later).unwrap().0,
                "second".into(),
                true,
                None,
                w,
                cx,
            );
            s.activate(1, w, cx);
            s.save_all(w, cx);
        });
    })
    .unwrap();
    cx.run_until_parked();
    answer(cx, "继续编辑");
    assert_eq!(fs::read(&later).unwrap(), b"later");
    assert_eq!(app.text(cx), "first");
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            assert!(s.tabs.iter().all(|t| t.dirty && !t.saving));
            s.save_all(w, cx);
        });
    })
    .unwrap();
    cx.run_until_parked();
    fs::set_permissions(&path, original).unwrap();
    answer(cx, "重试");
    assert_eq!(fs::read(&path).unwrap(), b"first");
    assert_eq!(fs::read(&later).unwrap(), b"second");
    cx.update(|cx| assert!(app.view.read(cx).tabs.iter().all(|t| !t.dirty && !t.saving)));
}

#[gpui_kit::test]
fn overwrite_interrupted_by_find_ime_releases_the_destination(cx: &mut TestAppContext) {
    use gpui_kit::EntityInputHandler;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("existing.txt");
    fs::write(&path, "before").unwrap();
    let app = Fixture::new(cx, "draft");
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            s.layout.locale = "en-US".into();
            s.find(false, false, false, w, cx);
            let query = s.tabs[0].search.as_ref().unwrap().query_input();
            let attempt = crate::files::SaveAttempt {
                id: s.tabs[0].id,
                revision: s.tabs[0].revision,
                destination: storage::SaveDestination::save_as(path.clone()),
                close: true,
                batch: None,
            };
            s.tabs[0].saving = true;
            s.pending_save = Some(path.clone());
            s.native_dialog = true;
            query.update(cx, |q, cx| {
                q.replace_and_mark_text_in_range(None, "wen", Some(3..3), w, cx)
            });
            assert!(!s.approve_reservation(&attempt, MessageDialogResult::Yes, w, cx));
            assert!(s.composing(cx) && !s.native_dialog && s.pending_save.is_none());
            assert!(s.tabs[0].dirty && !s.tabs[0].saving);
            let notice = s.notice.as_deref().unwrap();
            assert!(
                notice.contains("composition")
                    && notice.contains(&crate::menus::display_path(&path))
            );
        });
    })
    .unwrap();
    assert_eq!(fs::read(path).unwrap(), b"before");
}

#[gpui_kit::test]
fn untitled_draft_survives_a_blocked_destination_and_ime_during_retry(cx: &mut TestAppContext) {
    use gpui_kit::EntityInputHandler;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("new.txt");
    let original = read_only(&path);
    let app = Fixture::new(cx, "draft");
    save_and_close(&app, cx);
    cx.simulate_new_path_selection(|_| Some(path.clone()));
    cx.run_until_parked();
    assert!(cx.has_pending_prompt());
    fs::set_permissions(&path, original).unwrap();
    fs::remove_file(&path).unwrap();
    cx.update_window(app.window.into(), |_, w, cx| {
        let editor = app.view.read(cx).tabs[0].editor.clone();
        editor.update(cx, |state, cx| {
            state.replace_and_mark_text_in_range(None, "zhong", Some(5..5), w, cx);
        });
    })
    .unwrap();
    answer(cx, "Retry");
    assert!(!path.exists());
    cx.update_window(app.window.into(), |_, w, cx| {
        let s = app.view.read(cx);
        assert!(s.composing(cx) && !s.native_dialog && s.pending_save.is_none());
        let notice = s.notice.as_ref().unwrap();
        assert!(
            notice.contains("composition") && notice.contains(&crate::menus::display_path(&path))
        );
        let editor = s.tabs[0].editor.clone();
        editor.update(cx, |state, cx| {
            state.replace_text_in_range(None, "中", w, cx)
        });
    })
    .unwrap();
    cx.run_until_parked();
    cx.update(|cx| {
        app.view.update(cx, |s, cx| {
            assert!(s.flush(cx));
            let saved = s.store.load().unwrap();
            assert!(saved.tabs[0].doc.path.is_none());
            assert_eq!(saved.tabs[0].draft.as_deref(), Some("中draft"));
        });
    });
}
