use super::*;
use core::prelude::v1::test;
use std::fs;

fn request(root: &Path, scope: Scope, query: &str) -> Request {
    let home = root.join(".profile");
    fs::create_dir_all(&home).unwrap();
    Request {
        scope,
        options: Options {
            query: query.into(),
            ..Default::default()
        },
        roots: vec![root.to_owned()],
        buffers: vec![],
        store: Arc::new(Store::open(&home).unwrap()),
        cancelled: Arc::new(AtomicBool::new(false)),
    }
}

fn buffer(id: usize, path: Option<PathBuf>, body: &str) -> Buffer {
    Buffer {
        id,
        revision: 1,
        name: path
            .as_deref()
            .map(menus::display_path)
            .unwrap_or_else(|| format!("draft-{id}")),
        doc: Document {
            path,
            ..Default::default()
        },
        body: Some(Rope::from(body)),
    }
}

#[test]
fn overlapping_roots_prefer_unsaved_editor_and_ignore_reserved_files() {
    let tmp = tempfile::tempdir().unwrap();
    let folder = tmp.path().canonicalize().unwrap();
    let nested = folder.join("nested");
    fs::create_dir(&nested).unwrap();
    let a = nested.join("A.log");
    fs::write(&a, "abc disk").unwrap();
    fs::write(nested.join("B.log"), "ABC\r\n").unwrap();
    fs::write(folder.join("other.txt"), "abc").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&folder, nested.join("loop")).unwrap();
    let mut req = request(&folder, Scope::Folders, "abc");
    fs::write(folder.join(".profile/session.json"), "abc").unwrap();
    req.roots.push(nested);
    req.options.globs = "*.log,*.json".into();
    req.buffers.push(buffer(7, Some(a), "abc unsaved"));
    let report = req.run().unwrap();
    assert_eq!(report.extract(), "abc unsaved\nABC");
    assert_eq!(report.matches, 2);
    assert!(matches!(
        report.rows[0].source.version,
        Version::Editor(7, 1)
    ));
}

#[test]
fn names_search_uses_path_filters_and_skips_excluded_subtrees() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    fs::create_dir(root.join("out")).unwrap();
    fs::write(root.join("out/log.json"), b"\0").unwrap();
    fs::write(root.join("日志.JSON"), b"\0").unwrap();
    let mut req = request(root, Scope::Names, "json");
    req.options.globs = "*.json,!out/".into();
    let report = req.run().unwrap();
    assert_eq!(report.rows.len(), 1);
    assert!(report.rows[0].line.ends_with("/日志.JSON"));
}

#[test]
fn basename_globs_do_not_match_parent_names_and_folder_masks_accept_backslashes() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("backup-folder");
    fs::create_dir_all(root.join("skip")).unwrap();
    fs::write(root.join("keep.log"), "").unwrap();
    fs::write(root.join("backup.log"), "").unwrap();
    fs::write(root.join("skip/drop.log"), "").unwrap();
    let mut req = request(&root, Scope::Names, "log");
    req.options.globs = "*.log,!*backup*,!skip\\".into();
    let report = req.run().unwrap();
    assert_eq!(report.rows.len(), 1);
    assert!(report.rows[0].line.ends_with("/keep.log"));
}

#[test]
fn merged_context_excludes_surrounding_lines_from_copy_and_keeps_offsets() {
    let tmp = tempfile::tempdir().unwrap();
    let mut req = request(tmp.path(), Scope::Open, "ERR|WARN");
    let body = "start\n中文\nWARN ERR\nfirst\nsecond\nERR\nlast\nend\nomit";
    req.buffers.push(buffer(3, None, body));
    req.options.mode = Mode::Keywords;
    req.options.context = true;
    let report = req.run().unwrap();
    assert_eq!(report.matches, 2);
    assert_eq!(report.rows.len(), 8);
    assert_eq!(report.rows[2].spans, vec![(0..4, 1), (5..8, 0)]);
    assert_eq!(report.rows[5].start, body.rfind("ERR").unwrap());
    assert_eq!(report.extract(), "WARN ERR\nERR");
}

#[test]
fn query_errors_cancel_and_limits_are_explicit() {
    let tmp = tempfile::tempdir().unwrap();
    let mut req = request(tmp.path(), Scope::Open, "(bad");
    req.options.mode = Mode::Regex;
    assert!(matches!(req.run(), Err(Invalid::Query)));
    let mut req = request(tmp.path(), Scope::Open, "x");
    req.buffers.push(buffer(1, None, "x\nx"));
    req.cancelled.store(true, Ordering::Relaxed);
    assert_eq!(req.run().unwrap().matches, 0);
    let mut req = request(tmp.path(), Scope::Open, "^x");
    req.options.mode = Mode::Regex;
    req.buffers.push(buffer(1, None, &"x\n".repeat(5001)));
    let report = req.run().unwrap();
    assert_eq!(report.matches, 5000);
    assert!(report.limited);
}

#[test]
fn parse_local_path_and_one_based_location() {
    let (path, where_) = jump::parse("(src/路径.rs:11:2)").unwrap();
    assert_eq!(path, Path::new("src/路径.rs"));
    let location = where_.unwrap();
    assert_eq!((location.line, location.column), (10, 1));
    assert!(jump::parse("https://example.org/path.txt:23").is_none());
    assert!(jump::parse(r"\\example.org\file").is_none());
    assert!(jump::parse(r"\/example.org\file").is_none());
    assert!(jump::parse(r"/\example.org\file").is_none());
    #[cfg(windows)]
    assert!(jump::parse(r"C:document.txt").is_none());
    assert!(jump::parse("a\nb").is_none());
}

#[test]
fn relative_path_offers_each_candidate_once_and_ignores_reserved_files() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let req = request(&root, Scope::Names, "unused");
    let one = root.join("one");
    let two = root.join("two");
    for dir in [&one, &two, req.store.data_dir()] {
        fs::create_dir_all(dir).unwrap();
        fs::write(dir.join("session.json"), "{}").unwrap();
    }
    let bases = vec![
        two.clone(),
        one.clone(),
        two.clone(),
        req.store.data_dir().to_owned(),
    ];
    let choices = jump::candidates("session.json".into(), bases.clone(), &req.store);
    assert_eq!(
        choices,
        [two.join("session.json"), one.join("session.json")]
    );
    assert!(jump::candidates("../one/session.json".into(), bases, &req.store).is_empty());
    assert!(jump::candidates(one, vec![], &req.store).is_empty());
}

#[cfg(feature = "ui-tests")]
mod ui {
    use super::*;
    use crate::ui_tests::Fixture;

    #[gpui_kit::test]
    fn search_drafts_and_jump_to_non_active_match(cx: &mut TestAppContext) {
        let app = Fixture::new(cx, "中\nERR second\nlast");
        app.shortcut(cx, "n");
        app.input(cx, "empty");
        app.shortcut(cx, "shift-f");
        app.input(cx, "ERR");
        cx.executor().advance_clock(Duration::from_millis(280));
        cx.run_until_parked();
        app.render(cx);
        cx.update(|cx| {
            assert_eq!(
                app.view
                    .read(cx)
                    .explore
                    .panel
                    .as_ref()
                    .unwrap()
                    .report
                    .matches,
                1
            )
        });
        app.key(cx, "enter");
        assert_eq!(app.text(cx), "中\nERR second\nlast");
        assert_eq!(app.selections(cx), vec![4..7]);
        app.shortcut(cx, "shift-f");
        app.key(cx, "escape");
        assert_eq!(app.selections(cx), vec![4..7]);
        cx.update(|cx| assert!(!app.view.read(cx).explore.visible()));
    }
}

#[test]
fn name_search_does_not_match_every_file_under_a_similar_parent() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("orders");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("a.txt"), "").unwrap();
    let req = request(&root, Scope::Names, "orders");
    assert_eq!(req.run().unwrap().matches, 0);
    let req = request(&root, Scope::Names, "orders/a");
    let report = req.run().unwrap();
    assert_eq!(report.matches, 1);
    let row = &report.rows[0];
    assert_eq!(&row.line[row.spans[0].0.clone()], "orders/a");
}

#[test]
fn deferred_read_restores_manual_encoding_and_skips_binary_files() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("words");
    fs::write(&path, b"\xc3\xa9").unwrap();
    let (doc, text) = storage::read_as(&path, Some("Windows-1252")).unwrap();
    let mut req = request(tmp.path(), Scope::Open, &text);
    req.buffers.push(Buffer {
        id: 8,
        revision: 1,
        name: "words".into(),
        doc,
        body: None,
    });
    assert_eq!(req.run().unwrap().extract(), text);
    fs::write(tmp.path().join("binary"), b"text\0data").unwrap();
    let report = request(tmp.path(), Scope::Folders, "data").run().unwrap();
    assert_eq!(report.matches, 0);
    assert!(report.skipped >= 1);
}

#[cfg(feature = "ui-tests")]
mod overlay {
    use super::*;
    use crate::ui_tests::Fixture;
    use gpui_kit::test::TestWindowExt;

    #[gpui_kit::test]
    fn directory_query_uses_only_the_nearest_root_or_first_fallback(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let outer = temp.path().canonicalize().unwrap();
        let inner = outer.join("nested");
        fs::create_dir(&inner).unwrap();
        let file = inner.join("notes.txt");
        fs::write(&file, "keyword").unwrap();
        fs::write(outer.join("outside.txt"), "keyword").unwrap();
        let mut layout = Layout::default();
        layout.set_folder_roots(
            [outer.clone(), inner.clone()]
                .map(|path| session::FolderRoot {
                    path,
                    ..Default::default()
                })
                .into(),
        );
        let app = Fixture::restore(cx, layout, storage::read(&file).unwrap().0, None);
        app.shortcut(cx, "shift-f");
        app.input(cx, "keyword");
        cx.executor().advance_clock(Duration::from_millis(280));
        cx.run_until_parked();
        cx.update(|cx| {
            let panel = app.view.read(cx).explore.panel.as_ref().unwrap();
            assert_eq!(panel.folder(), Some(inner.as_path()));
            assert_eq!(panel.report.matches, 1);
            assert_eq!(
                panel.report.rows[0].source.path.as_deref(),
                Some(file.as_path())
            );
        });
        app.key(cx, "escape");
        app.shortcut(cx, "n");
        app.shortcut(cx, "shift-f");
        cx.update(|cx| {
            let panel = app.view.read(cx).explore.panel.as_ref().unwrap();
            assert_eq!(panel.folder(), Some(outer.as_path()));
        });
    }

    #[gpui_kit::test]
    fn preedit_protects_the_search_field_and_draft(cx: &mut TestAppContext) {
        let app = Fixture::new(cx, "original");
        app.shortcut(cx, "shift-f");
        let field = cx.update(|cx| {
            app.view
                .read(cx)
                .explore
                .panel
                .as_ref()
                .unwrap()
                .query
                .clone()
        });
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
            let s = app.view.read(cx);
            assert!(s.explore.composing(cx));
            assert!(field.focus_handle(cx).is_focused(w));
            assert_eq!(field.read(cx).value().as_ref(), "wen");
            field.update(cx, |q, cx| q.replace_text_in_range(None, "文", w, cx));
        })
        .unwrap();
        app.key(cx, "escape");
        assert_eq!(app.text(cx), "original");
    }

    #[gpui_kit::test]
    fn filtering_can_export_lines_without_modifying_original(cx: &mut TestAppContext) {
        let text = "abc WARN and ERROR\ninfo\nERROR x";
        let app = Fixture::new(cx, text);
        cx.simulate_window_resize(app.window.into(), size(px(400.), px(300.)));
        cx.update_window(app.window.into(), |_, w, cx| {
            app.view
                .update(cx, |s, cx| s.show_explore(Scope::Lines, w, cx));
        })
        .unwrap();
        app.render(cx);
        app.input(cx, "ERROR");
        cx.executor().advance_clock(Duration::from_millis(280));
        cx.run_until_parked();
        app.render(cx);
        cx.update_window(app.window.into(), |_, w, cx| {
            assert!(w.find("explore-panel").bounds().right() <= px(400.));
            app.view.update(cx, |s, cx| s.collect_lines(true, w, cx));
        })
        .unwrap();
        assert_eq!(app.text(cx), "abc WARN and ERROR\nERROR x");
        app.key(cx, "ctrl-tab");
        assert_eq!(app.text(cx), text);
    }
}
