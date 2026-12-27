use super::*;
use crate::{session::FolderRoot, ui_tests::Fixture};
use core::prelude::v1::test;
use gpui_kit::TestAppContext;
use notify::event::{CreateKind, RemoveKind};
use std::fs;

impl Workspace {
    // Deliver one event inside another UI action, before the executor is
    // allowed to finish an open or save.
    pub(crate) fn simulate_watch_write(&mut self, path: &Path, w: &mut Window, cx: &mut Cx) {
        let mut changes = Changes::default();
        let kind = EventKind::Modify(notify::event::ModifyKind::Data(
            notify::event::DataChange::Content,
        ));
        let event = notify::Event::new(kind).add_path(path.to_owned());
        changes.add(Event::Disk(event));
        self.changed(changes, w, cx);
    }
}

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
fn startup_rechecks_a_restored_draft_after_registration(cx: &mut TestAppContext) {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("original.txt");
    fs::write(&file, "original").unwrap();
    let doc = storage::read(&file).unwrap().0;
    let app = Fixture::with_tab(cx, doc, Some("local".into()));
    let (ready, registered) = async_channel::bounded(1);
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            s.probe_tabs(Probe::AfterRegistration(registered), w, cx)
        });
    })
    .unwrap();
    fs::remove_file(&file).unwrap();
    cx.executor().advance_clock(Duration::from_millis(500));
    cx.run_until_parked();
    cx.update(|cx| assert!(app.view.read(cx).watch.unavailable.is_empty()));
    ready.try_send(()).unwrap();
    cx.run_until_parked();
    cx.update(|cx| {
        let s = app.view.read(cx);
        assert!(s.watch.unavailable.contains(&s.tabs[0].id));
        assert!(s.tabs[0].dirty);
    });
    assert_eq!(app.text(cx), "local");
}

#[gpui_kit::test]
fn changes_before_runtime_attach_and_rearm_need_no_later_disk_event(cx: &mut TestAppContext) {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().canonicalize().unwrap();
    let file = dir.join("note.txt");
    fs::write(&file, "opened").unwrap();
    let app = Fixture::with_tab(cx, Document::default(), None);
    let (tx, plans) = async_channel::unbounded();
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view.update(cx, |s, cx| {
            s.watch.registrations = Some(tx);
            s.open(vec![file.clone()], w, cx);
        })
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(app.text(cx), "opened");

    let mut watches = Watches::default();
    for body in ["before first attach", "before rearm"] {
        if !watches.active.is_empty() {
            cx.update(|cx| {
                app.view.update(cx, |s, _| {
                    s.watch.register(HashSet::from([dir.clone()]));
                })
            });
        }
        let plan = plans.try_recv().unwrap();
        fs::write(&file, body).unwrap();
        let (tx, events) = async_channel::unbounded();
        watches.update(&mut notify::NullWatcher, plan, &|event| {
            tx.try_send(event).unwrap()
        });
        let mut changes = Changes::default();
        changes.add(events.try_recv().unwrap());
        assert!(events.is_empty());
        cx.update_window(app.window.into(), |_, w, cx| {
            app.view.update(cx, |s, cx| s.changed(changes, w, cx));
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(app.text(cx), body);
        assert!(plans.is_empty());
    }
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

    // A full rescan has no paths and may hide a directory replacement.
    fs::write(&file, "four").unwrap();
    dispatch(&app, cx, vec![notify::Event::new(EventKind::Any)]);
    assert_eq!(rx.try_recv().unwrap().rearm, plan.dirs);
    assert_eq!(app.text(cx), "four");
}

#[gpui_kit::test]
fn replacing_an_ancestor_refreshes_descendant_tabs_and_watches(cx: &mut TestAppContext) {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let a = root.join("A");
    let b = a.join("B");
    let sibling = root.join("AB");
    let file = b.join("n.txt");
    let old = root.join("A.old");
    let new = root.join("A.new");
    fs::create_dir_all(&b).unwrap();
    fs::create_dir(&sibling).unwrap();
    fs::write(&file, "one").unwrap();
    fs::create_dir_all(new.join("B")).unwrap();
    fs::write(new.join("B/n.txt"), "two").unwrap();
    let (doc, _) = storage::read(&file).unwrap();
    let mut layout = Layout::default();
    layout.set_folder_roots(vec![FolderRoot {
        path: root.clone(),
        expanded: vec![a.clone(), b.clone(), sibling.clone()],
        ..Default::default()
    }]);
    let app = Fixture::restore(cx, layout, doc, None);
    assert_eq!(app.text(cx), "one");
    let (tx, rx) = async_channel::unbounded();
    cx.update(|cx| {
        app.view.update(cx, |s, _| {
            s.watch.registrations = Some(tx);
            s.sync_watch();
        })
    });
    let init = rx.try_recv().unwrap();
    assert!(init.dirs.contains(&b));
    assert!(init.dirs.contains(&sibling));
    fs::rename(&a, &old).unwrap();
    fs::rename(&new, &a).unwrap();
    let kind = EventKind::Modify(notify::event::ModifyKind::Name(
        notify::event::RenameMode::Both,
    ));
    dispatch(
        &app,
        cx,
        vec![
            notify::Event::new(kind).add_path(a.clone()).add_path(old),
            notify::Event::new(kind).add_path(new).add_path(a.clone()),
        ],
    );
    let plan = rx.try_recv().unwrap();
    assert_eq!(plan.rearm, HashSet::from([a, b]));
    assert_eq!(app.text(cx), "two");
}

#[gpui_kit::test]
fn explicit_reload_retries_a_missing_watch_even_after_removing_the_root(cx: &mut TestAppContext) {
    let tmp = tempfile::tempdir().unwrap();
    let parent = tmp.path().canonicalize().unwrap();
    let root = parent.join("project");
    let file = root.join("n.txt");
    fs::create_dir(&root).unwrap();
    fs::write(&file, "text").unwrap();
    let doc = storage::read(&file).unwrap().0;
    fs::rename(&root, parent.join("offline")).unwrap();
    let layout = Layout {
        root: Some(root.clone()),
        collapsed: false,
        ..Default::default()
    };
    let app = Fixture::restore(cx, layout, doc, None);
    let (tx, rx) = async_channel::unbounded();
    cx.update(|cx| {
        app.view.update(cx, |s, _| {
            s.watch.registrations = Some(tx);
            s.sync_watch();
        })
    });
    let init = rx.try_recv().unwrap();
    assert_eq!(init.dirs, HashSet::from([parent.clone(), root.clone()]));
    cx.update(|cx| app.view.update(cx, |s, cx| s.close_folder(cx)));
    cx.run_until_parked();
    let plan = rx.try_recv().unwrap();
    assert_eq!(plan.dirs, HashSet::from([root.clone()]));
    assert!(rx.is_empty());
    fs::rename(parent.join("offline"), &root).unwrap();
    fs::write(&file, "restored").unwrap();
    cx.update_window(app.window.into(), |_, w, cx| {
        app.view
            .update(cx, |s, cx| s.read_again(0, true, None, w, cx))
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(app.text(cx), "restored");
    let retry = rx.try_recv().unwrap();
    assert_eq!(retry.dirs, plan.dirs);
    assert_eq!(retry.rearm, HashSet::from([root]));
    assert!(rx.is_empty());
    fs::write(&file, "external").unwrap();
    dispatch(
        &app,
        cx,
        vec![notify::Event::new(EventKind::Create(CreateKind::File)).add_path(file)],
    );
    assert_eq!(app.text(cx), "external");
    assert!(rx.is_empty());
}
