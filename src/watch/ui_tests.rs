use super::*;
use crate::{session::FolderRoot, ui_tests::Fixture};
use core::prelude::v1::test;
use gpui_kit::TestAppContext;
use notify::event::{CreateKind, RemoveKind};
use std::fs;

fn dispatch(app: &Fixture, cx: &mut TestAppContext, events: Vec<notify::Event>) {
    let mut changes = Changes::default();
    for event in events {
        changes.add(Event::Disk(event));
    }
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| s.changed(changes, w, cx));
    })
    .unwrap();
    cx.run_until_parked();
}

#[gpui_kit::test]
fn nested_roots_share_watches_and_closing_them_keeps_the_open_file(cx: &mut TestAppContext) {
    let tmp = tempfile::tempdir().unwrap();
    let parent = tmp.path().canonicalize().unwrap();
    let root = parent.join("project");
    let nested = root.join("notes");
    let file = nested.join("todo.txt");
    let offline = parent.join("offline");
    fs::create_dir_all(&nested).unwrap();
    fs::write(&file, "one").unwrap();
    let (doc, _) = storage::read(&file).unwrap();
    let mut layout = Layout::default();
    layout.set_folder_roots(vec![
        FolderRoot {
            path: root.clone(),
            expanded: vec![nested.clone()],
            ..Default::default()
        },
        FolderRoot {
            path: nested.clone(),
            ..Default::default()
        },
        FolderRoot {
            path: offline.clone(),
            ..Default::default()
        },
    ]);
    let app = Fixture::restore(cx, layout, doc, None);
    // Capture the actual plans without starting a system watcher on the
    // in-memory window's executor. The system backend has its own test.
    let (tx, rx) = async_channel::unbounded();
    cx.update(|cx| {
        app.view.update(cx, |s, _| {
            s.watch.registrations = Some(tx);
            s.sync_watch();
            s.sync_watch();
        })
    });
    assert_eq!(
        rx.try_recv().unwrap().dirs,
        HashSet::from([parent, root.clone(), nested.clone()])
    );
    assert!(rx.is_empty());

    fs::create_dir(&offline).unwrap();
    dispatch(
        &app,
        cx,
        vec![notify::Event::new(EventKind::Create(CreateKind::Folder)).add_path(offline.clone())],
    );
    assert_eq!(
        rx.try_recv().unwrap().dirs,
        HashSet::from([offline, root, nested.clone()])
    );
    assert!(rx.is_empty());

    cx.update(|cx| app.view.update(cx, |s, cx| s.close_folder(cx)));
    assert_eq!(rx.try_recv().unwrap().dirs, HashSet::from([nested.clone()]));
    assert!(rx.is_empty());
    fs::write(&file, "two").unwrap();
    dispatch(
        &app,
        cx,
        vec![notify::Event::new(EventKind::Create(CreateKind::File)).add_path(file.clone())],
    );
    assert_eq!(app.text(cx), "two");
    assert!(rx.is_empty());

    // A directory replacement in a single debounce interval invalidates
    // the old handle even when the set of paths hasn't changed.
    fs::write(&file, "three").unwrap();
    dispatch(
        &app,
        cx,
        vec![
            notify::Event::new(EventKind::Remove(RemoveKind::Folder)).add_path(nested.clone()),
            notify::Event::new(EventKind::Create(CreateKind::Folder)).add_path(nested.clone()),
        ],
    );
    let plan = rx.try_recv().unwrap();
    assert_eq!(plan.dirs, HashSet::from([nested]));
    assert_eq!(plan.rearm, plan.dirs);
    assert_eq!(app.text(cx), "three");
}
