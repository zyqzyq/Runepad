use crate::{Cx, Workspace, session::FolderRoot, ui_tests::Fixture};
use gpui_kit::{AppContext, TestAppContext, Window, test::TestWindowExt};
use std::fs;

fn run<R>(
    app: &Fixture,
    cx: &mut TestAppContext,
    action: impl FnOnce(&mut Workspace, &mut Window, &mut Cx) -> R,
) -> R {
    let result = cx
        .update_window(app.window.into(), |_, w, cx| {
            app.view.update(cx, |s, cx| action(s, w, cx))
        })
        .unwrap();
    cx.run_until_parked();
    app.render(cx);
    result
}

#[gpui_kit::test]
fn folder_confirmation_mnemonic_is_local_to_windows(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, "draft");
    for (locale, replace, plain, windows) in [
        ("zh-CN", true, "打开文件夹", "打开文件夹(&O)"),
        ("zh-CN", false, "添加文件夹", "添加文件夹(&O)"),
        ("en-US", true, "Open folders", "&Open folders"),
        ("en-US", false, "Add folders", "Add f&olders"),
    ] {
        run(&app, cx, |s, w, cx| {
            s.layout.locale = locale.into();
            if replace {
                s.pick_folder(w, cx);
            } else {
                s.add_folder(w, cx);
            }
        });
        cx.simulate_path_prompt_response(|options| {
            let expected = if cfg!(windows) { windows } else { plain };
            assert_eq!(options.prompt.as_deref(), Some(expected));
            None
        });
        cx.run_until_parked();
    }
}

#[gpui_kit::test]
fn native_folder_prompt_allows_multiple_and_cancel_keeps_the_current_roots(
    cx: &mut TestAppContext,
) {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().canonicalize().unwrap();
    let [a, b, c] = ["Atlas", "Beacon", "Notes"].map(|name| base.join(name));
    for path in [&a, &b, &c] {
        fs::create_dir(path).unwrap();
    }
    let app = Fixture::new(cx, "draft");
    app.shortcut(cx, "shift-o");
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|options| {
        assert!(options.directories && options.multiple && !options.files);
        Some(vec![a.clone(), b.clone()])
    });
    cx.run_until_parked();
    run(&app, cx, |s, w, cx| {
        assert!(s.layout.root_paths().eq([a.as_path(), b.as_path()]));
        assert_eq!(s.layout.recent_folders, [a.clone(), b.clone()]);
        s.add_folder(w, cx);
        s.pick_folder(w, cx);
    });
    cx.simulate_path_prompt_response(|options| {
        assert!(options.directories && options.multiple && !options.files);
        Some(vec![b.clone(), c.clone()])
    });
    cx.run_until_parked();
    assert!(!cx.did_prompt_for_paths());
    app.shortcut(cx, "shift-o");
    cx.simulate_path_prompt_response(|_| None);
    cx.run_until_parked();
    run(&app, cx, |s, _, _| {
        assert!(!s.native_dialog);
        assert_eq!(s.layout.recent_folders, [b.clone(), c.clone(), a.clone()]);
        assert!(
            s.layout
                .root_paths()
                .eq([a.as_path(), b.as_path(), c.as_path()])
        );
    });
}

#[gpui_kit::test]
fn file_operations_protect_nested_roots_and_refresh_each_occurrence(cx: &mut TestAppContext) {
    use crate::tree_actions::Operation;

    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let parent = root.join("project");
    let inner = parent.join("src");
    let branch = inner.join("branch");
    let renamed = inner.join("moved");
    fs::create_dir_all(&branch).unwrap();
    let mut layout = crate::Layout::default();
    layout.set_folder_roots(vec![
        FolderRoot {
            path: root.clone(),
            expanded: vec![parent.clone(), inner.clone(), branch.clone()],
            collapsed: false,
        },
        FolderRoot {
            path: inner.clone(),
            expanded: vec![branch.clone()],
            collapsed: true,
        },
    ]);
    let app = Fixture::restore(cx, layout, crate::Document::default(), Some("draft".into()));
    run(&app, cx, |s, w, cx| {
        assert_eq!(s.root_paths(), [root, inner.clone()]);
        assert!(s.layout.recent_folders.is_empty());
        s.manage_entry(
            Operation::rename(&parent, true).unwrap(),
            parent.clone(),
            "blocked".into(),
            w,
            cx,
        );
    });
    run(&app, cx, |s, _, cx| {
        assert!(parent.is_dir() && inner.is_dir());
        assert!(s.notice.is_some());
        s.toggle_dir(s.tree.roots[1].id, inner.clone(), cx);
    });
    run(&app, cx, |s, w, cx| {
        assert!(s.tree.roots.iter().all(|r| r.entries.contains_key(&branch)));
        s.manage_entry(
            Operation::rename(&branch, true).unwrap(),
            branch.clone(),
            "moved".into(),
            w,
            cx,
        );
    });
    run(&app, cx, |s, w, cx| {
        assert!(renamed.is_dir() && !branch.exists());
        for r in &s.tree.roots {
            assert!(r.open.contains(&renamed) && !r.open.contains(&branch));
            assert!(r.entries.contains_key(&renamed) && !r.entries.contains_key(&branch));
        }
        s.manage_entry(Operation::NewFolder, renamed.clone(), "child".into(), w, cx);
    });
    run(&app, cx, |s, _, _| {
        for r in &s.tree.roots {
            assert!(
                r.entries[&renamed]
                    .iter()
                    .any(|entry| entry.dir && entry.name == "child")
            );
        }
    });
    assert_eq!(app.text(cx), "draft");
}

#[gpui_kit::test]
fn folder_batches_deduplicate_and_keep_the_tree_on_failed_replace(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().canonicalize().unwrap();
    let [a, b, c] = ["笔记", "B", "C"].map(|name| base.join(name));
    let child = a.join("src");
    fs::create_dir_all(&child).unwrap();
    fs::create_dir(&b).unwrap();
    fs::create_dir(&c).unwrap();
    let app = Fixture::new(cx, "draft");
    run(&app, cx, |s, w, cx| {
        s.choose_folders(
            vec![dir.path().join("笔记"), b.clone(), a.clone()],
            true,
            w,
            cx,
        );
    });
    let id = run(&app, cx, |s, _, cx| {
        assert!(s.layout.root_paths().eq([a.as_path(), b.as_path()]));
        let id = s.tree.roots[0].id;
        s.toggle_dir(id, child.clone(), cx);
        id
    });
    run(&app, cx, |s, w, cx| {
        s.choose_folders(vec![b.clone(), c.clone(), c.clone()], false, w, cx);
    });
    let before = run(&app, cx, |s, w, cx| {
        assert!(
            s.layout
                .root_paths()
                .eq([a.as_path(), b.as_path(), c.as_path()])
        );
        assert_eq!(s.tree.roots[0].id, id);
        let layout = s.layout.folder_roots();
        s.choose_folders(
            vec![base.join("missing"), base.join("offline")],
            true,
            w,
            cx,
        );
        layout
    });
    run(&app, cx, |s, w, cx| {
        assert_eq!(s.layout.folder_roots(), before);
        assert!(s.tree.roots[0].entries.contains_key(&child));
        assert!(s.notice.is_some());
        s.choose_folders(vec![c.clone(), a.clone()], true, w, cx);
    });
    cx.update(|cx| {
        let s = app.view.read(cx);
        assert!(s.layout.root_paths().eq([c.as_path(), a.as_path()]));
        assert_eq!(s.tree.roots.len(), 2);
    });
    assert_eq!(app.text(cx), "draft");
}

#[gpui_kit::test]
fn stale_refresh_cannot_consume_a_newer_read_or_its_watcher_retry(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().canonicalize().unwrap();
    let app = Fixture::new(cx, "draft");
    run(&app, cx, |s, w, cx| {
        s.choose_folders(vec![path.clone()], true, w, cx);
    });
    run(&app, cx, |s, _, cx| {
        let id = s.tree.roots[0].id;
        s.refresh_dir(id, path.clone(), cx);
        let old = s.tree.roots[0].requests[&path];
        s.refresh_dir(id, path.clone(), cx);
        let current = s.tree.roots[0].requests[&path];
        assert_ne!(old, current);
        s.refresh_visible(&path, cx);
        s.refresh_visible(&path, cx);
        s.finish_listing(id, path.clone(), old, Err("obsolete".into()), cx);
        let root = &s.tree.roots[0];
        assert_eq!(root.requests[&path], current);
        assert!(root.errors.is_empty() && root.recheck.contains(&path));
        s.finish_listing(id, path.clone(), current, Ok((path.clone(), vec![])), cx);
        let root = &s.tree.roots[0];
        assert_ne!(root.requests[&path], current);
        assert!(root.recheck.is_empty());
        assert!(s.notice.is_none());
    });
    run(&app, cx, |s, _, _| {
        let root = &s.tree.roots[0];
        assert!(root.requests.is_empty() && root.errors.is_empty());
        assert!(root.entries.contains_key(&path));
    });
}

#[gpui_kit::test]
fn newer_folder_requests_supersede_queued_roots_but_keep_dropped_files(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().canonicalize().unwrap();
    let [a, b, c] = ["A", "B", "C"].map(|name| base.join(name));
    for root in [&a, &b, &c] {
        fs::create_dir(root).unwrap();
    }
    let file = a.join("note.txt");
    fs::write(&file, "keep").unwrap();
    let app = Fixture::new(cx, "draft");
    run(&app, cx, |s, w, cx| {
        s.choose_folders(vec![a.clone()], false, w, cx);
        s.choose_folders(vec![b.clone()], true, w, cx);
        s.choose_folders(vec![c.clone()], false, w, cx);
        s.choose_folders(vec![a.clone()], false, w, cx);
    });
    run(&app, cx, |s, w, cx| {
        assert!(
            s.layout
                .root_paths()
                .eq([b.as_path(), c.as_path(), a.as_path()])
        );
        s.drop_paths(vec![file.clone(), base], w, cx);
        s.close_folder(cx);
    });
    cx.update(|cx| {
        let s = app.view.read(cx);
        assert!(s.tree.roots.is_empty());
        assert!(s.layout.root_paths().next().is_none());
        assert_eq!(s.tabs[s.layout.active].doc.path.as_ref(), Some(&file));
    });
    assert_eq!(app.text(cx), "keep");
}

#[gpui_kit::test]
fn nested_roots_restore_independent_expansion_after_reorder(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().canonicalize().unwrap().join("project");
    let src = project.join("src");
    let lib = src.join("lib");
    fs::create_dir_all(&lib).unwrap();
    let app = Fixture::new(cx, "keep");
    run(&app, cx, |s, w, cx| {
        s.choose_folders(vec![project.clone(), src.clone()], true, w, cx);
    });
    let (outer, inner) = run(&app, cx, |s, _, cx| {
        let outer = s.tree.roots[0].id;
        let inner = s.tree.roots[1].id;
        s.toggle_dir(outer, src.clone(), cx);
        s.toggle_dir(inner, lib.clone(), cx);
        (outer, inner)
    });
    run(&app, cx, |s, _, cx| {
        assert_eq!(s.tree.roots[0].visible, [project.clone(), src.clone()]);
        assert_eq!(s.tree.roots[1].visible, [src.clone(), lib.clone()]);
        // Collapse and reorder while the child read is still in flight.
        s.refresh_dir(inner, lib.clone(), cx);
        s.toggle_dir(inner, src.clone(), cx);
        s.reorder_root(outer, inner, cx);
    });
    let checkpoint = run(&app, cx, |s, _, cx| {
        assert_eq!(s.tree.roots[0].id, inner);
        assert!(s.tree.roots[0].entries.is_empty());
        assert_eq!(s.tree.roots[1].visible, [project.clone(), src.clone()]);
        assert!(s.flush(cx));
        s.store.load().unwrap()
    });
    assert_eq!(
        checkpoint.layout.folder_roots(),
        [
            FolderRoot {
                path: src.clone(),
                expanded: vec![lib.clone()],
                collapsed: true,
            },
            FolderRoot {
                path: project.clone(),
                expanded: vec![src.clone()],
                collapsed: false,
            },
        ]
    );
    let reopened = Fixture::with_snapshot(cx, checkpoint);
    run(&reopened, cx, |s, _, cx| {
        assert!(s.tree.roots[0].entries.is_empty());
        assert_eq!(s.tree.roots[1].visible, [project.clone(), src.clone()]);
        s.toggle_dir(s.tree.roots[0].id, src.clone(), cx);
    });
    cx.update(|cx| {
        let s = reopened.view.read(cx);
        assert_eq!(s.tree.roots[0].visible, [src.clone(), lib]);
        assert_eq!(s.tree.roots[1].visible, [project, src]);
    });
}

#[gpui_kit::test]
fn external_mixed_drop_reaches_the_editor_and_root_rows(cx: &mut TestAppContext) {
    use gpui_kit::{ExternalPaths, FileDropEvent, InputEvent, point, px};

    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().canonicalize().unwrap();
    let [existing, z, a] = ["原目录", "Z", "A"].map(|name| base.join(name));
    for root in [&existing, &z, &a] {
        fs::create_dir(root).unwrap();
    }
    let first = z.join("日志 2.txt");
    let last = a.join("日志 1.txt");
    fs::write(&first, "first file").unwrap();
    fs::write(&last, "last file").unwrap();
    let app = Fixture::new(cx, "unsaved draft");
    run(&app, cx, |s, w, cx| {
        s.choose_folders(vec![existing.clone()], true, w, cx);
    });
    let (draft, root) = cx.update(|cx| {
        let s = app.view.read(cx);
        (s.tabs[0].editor.entity_id(), s.tree.roots[0].id)
    });

    // Match Windows' Entered → Pending → Submit sequence. Only Entered
    // carries the ordered paths. A repeated drop over a draggable root row
    // should activate the existing file without sorting or duplicating tabs.
    for (over_root, paths) in [
        (
            false,
            vec![first.clone(), z.clone(), last.clone(), a.clone()],
        ),
        (true, vec![a.clone(), first.clone()]),
    ] {
        cx.update_window(app.window.into(), |_, w, cx| {
            let position = if over_root {
                w.find(("folder-root", root as usize)).bounds().center()
            } else {
                app.view.read(cx).tabs[0]
                    .editor
                    .read(cx)
                    .input_bounds()
                    .center()
            };
            for event in [
                FileDropEvent::Entered {
                    position: position + point(px(6.), px(0.)),
                    paths: ExternalPaths(paths.into_iter().collect()),
                },
                FileDropEvent::Pending { position },
                FileDropEvent::Submit { position },
            ] {
                w.dispatch_event(event.to_platform_input(), cx);
                w.render_frame(cx);
            }
        })
        .unwrap();
        cx.run_until_parked();
        app.render(cx);
        cx.update(|cx| {
            let s = app.view.read(cx);
            assert!(
                s.layout
                    .root_paths()
                    .eq([existing.as_path(), z.as_path(), a.as_path()])
            );
            assert_eq!(s.tree.roots[0].id, root);
            assert_eq!(s.tabs.len(), 3);
            assert_eq!(s.tabs[0].editor.entity_id(), draft);
            assert_eq!(s.tabs[1].doc.path.as_ref(), Some(&first));
            assert_eq!(s.tabs[2].doc.path.as_ref(), Some(&last));
            for (tab, expected) in s
                .tabs
                .iter()
                .zip(["unsaved draft", "first file", "last file"])
            {
                assert_eq!(tab.editor.read(cx).text().to_string(), expected);
            }
            assert_eq!(s.layout.active, if over_root { 1 } else { 2 });
        });
    }
}

#[gpui_kit::test]
fn mixed_drop_appends_folders_and_removal_preserves_background_undo(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().canonicalize().unwrap();
    let [existing, a, b] = ["existing", "A", "B"].map(|name| base.join(name));
    for root in [&existing, &a, &b] {
        fs::create_dir(root).unwrap();
    }
    let first = a.join("todo.txt");
    let last = b.join("todo.txt");
    fs::write(&first, "one").unwrap();
    fs::write(&last, "two").unwrap();
    let app = Fixture::new(cx, "draft");
    run(&app, cx, |s, w, cx| {
        s.choose_folders(vec![existing.clone()], true, w, cx);
    });
    run(&app, cx, |s, w, cx| {
        s.drop_paths(
            vec![first.clone(), a.clone(), b.clone(), last.clone(), a.clone()],
            w,
            cx,
        );
    });
    assert_eq!(app.text(cx), "two");
    let editor = run(&app, cx, |s, w, cx| {
        assert!(
            s.layout
                .root_paths()
                .eq([existing.as_path(), a.as_path(), b.as_path()])
        );
        assert_eq!(s.tabs.len(), 3);
        assert_eq!(s.tabs[1].doc.path.as_ref(), Some(&first));
        assert_eq!(s.tabs[2].doc.path.as_ref(), Some(&last));
        s.activate(1, w, cx);
        s.tabs[1].editor.entity_id()
    });
    app.input(cx, "local ");
    let selection = app.selections(cx);
    run(&app, cx, |s, w, cx| {
        s.activate(2, w, cx);
        let id = s.tree.roots[1].id;
        s.refresh_dir(id, a.clone(), cx);
        s.remove_root(id, cx);
    });
    assert_eq!(app.text(cx), "two");
    run(&app, cx, |s, w, cx| {
        assert!(s.layout.root_paths().eq([existing.as_path(), b.as_path()]));
        assert_eq!(s.tree.roots.len(), 2);
        assert_eq!(s.tabs.len(), 3);
        assert_eq!(s.tabs[1].editor.entity_id(), editor);
        assert!(s.tabs[1].dirty);
        assert_eq!(s.tabs[1].doc.path.as_ref(), Some(&first));
        assert!(s.flush(cx));
        let saved = s.store.load().unwrap();
        assert_eq!(saved.tabs[1].draft.as_deref(), Some("local one"));
        s.activate(1, w, cx);
    });
    assert_eq!(app.selections(cx), selection);
    app.shortcut(cx, "z");
    assert_eq!(app.text(cx), "one");
    assert_eq!(fs::read_to_string(first).unwrap(), "one");
}

#[gpui_kit::test]
fn mixed_drop_keeps_initial_reservation_and_later_removal(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().canonicalize().unwrap();
    let b = a.join("more");
    let file = a.join("busy.txt");
    fs::create_dir(&b).unwrap();
    fs::write(&file, "reserved").unwrap();
    let app = Fixture::new(cx, "draft");
    run(&app, cx, |s, w, cx| {
        s.choose_folders(vec![a.clone()], true, w, cx)
    });
    run(&app, cx, |s, w, cx| {
        s.pending_save = Some(file.clone());
        s.drop_paths(vec![a.clone(), file, b.clone()], w, cx);
        s.pending_save = None;
        s.remove_root(s.tree.roots[0].id, cx);
    });
    run(&app, cx, |s, _, _| {
        assert!(s.layout.root_paths().eq([b.as_path()]));
        assert_eq!(s.tabs.len(), 1);
        assert!(s.notice.is_some());
    });
    assert_eq!(app.text(cx), "draft");
}

#[gpui_kit::test]
fn reveal_expands_only_the_nearest_root_and_scrolls_to_the_file(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let parent = dir.path().canonicalize().unwrap();
    let inner = parent.join("Atlas");
    let src = inner.join("src");
    let target = src.join("z.txt");
    fs::create_dir_all(&src).unwrap();
    for i in 0..40 {
        fs::write(src.join(format!("{i}.txt")), "sample").unwrap();
    }
    fs::write(&target, "target").unwrap();
    let mut layout = crate::Layout {
        collapsed: true,
        ..Default::default()
    };
    layout.set_folder_roots(
        [parent.clone(), inner.clone()]
            .map(|path| FolderRoot {
                path,
                collapsed: true,
                ..Default::default()
            })
            .into(),
    );
    let app = Fixture::restore(cx, layout, crate::storage::read(&target).unwrap().0, None);
    app.shortcut(cx, "shift-e");
    app.render(cx);
    run(&app, cx, |s, w, _| {
        assert!(!s.layout.collapsed);
        assert!(s.tree.roots[0].collapsed);
        assert!(s.tree.roots[0].entries.is_empty());
        assert_eq!(s.tree.roots[1].visible, [inner.clone(), src.clone()]);
        let key = format!("entry:{}:{}", s.tree.roots[1].id, target.display());
        let row = w.find(gpui_kit::SharedString::from(key));
        assert_eq!(row.label(), Some("z.txt"));
        assert!(
            s.tree
                .scroll
                .0
                .borrow()
                .base_handle
                .bounds()
                .contains(&row.bounds().center())
        );
        assert!(s.tree.reveal.is_none());
    });
    run(&app, cx, |s, w, cx| {
        s.collapse_roots(cx);
        s.reveal_active(cx);
        s.new_tab(w, cx);
    });
    run(&app, cx, |s, _, _| assert!(s.tree.reveal.is_none()));
}

#[gpui_kit::test]
fn dragging_and_removing_root_rows_keeps_single_header_usable(cx: &mut TestAppContext) {
    use gpui_kit::{
        InputEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, point, px,
    };
    let dir = tempfile::tempdir().unwrap();
    let [a, b] = ["one", "two"].map(|n| dir.path().canonicalize().unwrap().join(n));
    fs::create_dir(&a).unwrap();
    fs::create_dir(&b).unwrap();
    let app = Fixture::new(cx, "first");
    run(&app, cx, |s, w, cx| {
        s.choose_folders(vec![a.clone(), b.clone()], true, w, cx)
    });
    cx.update_window(app.window.into(), |_, w, cx| {
        let roots = &app.view.read(cx).tree.roots;
        let from = w
            .find(("folder-root", roots[0].id as usize))
            .bounds()
            .center();
        let to = w
            .find(("folder-root", roots[1].id as usize))
            .bounds()
            .center();
        let button = MouseButton::Left;
        w.simulate_mouse_move(from, cx);
        w.dispatch_event(
            MouseDownEvent {
                button,
                position: from,
                click_count: 1,
                ..Default::default()
            }
            .to_platform_input(),
            cx,
        );
        for position in [from + point(px(0.), px(9.)), to] {
            w.dispatch_event(
                MouseMoveEvent {
                    position,
                    pressed_button: Some(button),
                    ..Default::default()
                }
                .to_platform_input(),
                cx,
            );
            w.render_frame(cx);
        }
        w.dispatch_event(
            MouseUpEvent {
                button,
                position: to,
                click_count: 1,
                ..Default::default()
            }
            .to_platform_input(),
            cx,
        );
    })
    .unwrap();
    app.render(cx);
    cx.update_window(app.window.into(), |_, w, cx| {
        let s = app.view.read(cx);
        assert!(s.layout.root_paths().eq([b.as_path(), a.as_path()]));
        assert!(s.tree.roots.iter().all(|r| !r.collapsed));
        let id = s.tree.roots[0].id as usize;
        w.simulate_mouse_move(w.find(("folder-root", id)).bounds().center(), cx);
        w.render_frame(cx);
        w.click(("remove-root", id), cx);
    })
    .unwrap();
    app.render(cx);
    cx.update_window(app.window.into(), |_, w, cx| {
        assert_eq!(
            w.find("explorer-root").label(),
            Some(crate::menus::display_path(&a).as_str())
        );
        w.click("explorer-root", cx);
    })
    .unwrap();
    app.render(cx);
    run(&app, cx, |s, _, _| assert!(s.tree.roots[0].collapsed));
}

#[gpui_kit::test]
fn reveal_rejects_a_directory_replacing_the_active_file(cx: &mut TestAppContext) {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let target = root.join("n.txt");
    fs::write(&target, "a").unwrap();
    let layout = crate::Layout {
        root: Some(root.clone()),
        collapsed: false,
        ..Default::default()
    };
    let app = Fixture::restore(cx, layout, crate::storage::read(&target).unwrap().0, None);
    fs::rename(&target, root.join("old")).unwrap();
    fs::create_dir(&target).unwrap();
    run(&app, cx, |s, _, cx| s.refresh_visible(&root, cx));
    run(&app, cx, |s, _, cx| s.reveal_active(cx));
    run(&app, cx, |s, _, _| {
        let tree = &s.tree.roots[0];
        assert!(s.notice.is_some() && s.tree.reveal.is_none());
        assert!(tree.requests.is_empty() && !tree.open.contains(&target));
        assert!(
            !tree
                .rows
                .iter()
                .any(|r| matches!(r, super::Row::Status(path, _) if path == &target))
        );
    });
    assert_eq!(app.text(cx), "a");
}
