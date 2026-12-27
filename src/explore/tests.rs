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
fn folder_groups_distinguish_names_and_keep_nested_hits_in_the_deepest_root() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let a = root.join("甲").join("src");
    let nested = a.join("nested");
    let b = root.join("乙").join("src");
    let offline = root.join("offline");
    fs::create_dir_all(&nested).unwrap();
    fs::create_dir_all(&b).unwrap();
    let draft = nested.join("config.log");
    fs::write(a.join("config.log"), "前\n命中 1\n后").unwrap();
    fs::write(&draft, "disk").unwrap();
    fs::write(b.join("config.log"), "命中 2").unwrap();
    fs::write(b.join("ignored.txt"), "命中").unwrap();
    let mut req = request(&root, Scope::Folders, "命中");
    req.roots = vec![a.clone(), offline, b.clone(), nested.clone()];
    req.buffers.push(buffer(9, Some(draft), "命中 3"));
    req.options.globs = "*.log".into();
    req.options.context = true;
    let mut report = Report::default();
    let mut first = true;
    let tail = req
        .stream(|batch| {
            report.append(batch);
            if first {
                first = false;
                assert_eq!(report.extract(), "命中 1");
                assert_eq!(report.groups.len(), 1);
                assert_eq!(report.groups[0].rows, 0..2);
            }
        })
        .unwrap();
    assert!(!first);
    report.append(tail);
    assert_eq!(report.extract(), "命中 1\n命中 2\n命中 3");
    assert_eq!(report.skipped, 1);
    let groups = report.groups;
    assert_eq!(groups.len(), 4);
    assert_eq!(groups[0].label, "甲 · src");
    assert_eq!(groups[0].matches, 1);
    assert_eq!(groups[0].rows, 0..3);
    assert_eq!(groups[1].skipped, 1);
    assert_eq!(groups[1].rows, 3..3);
    assert_eq!(groups[2].label, "乙 · src");
    assert_eq!(groups[2].rows, 3..4);
    assert_eq!(groups[3].rows, 4..5);

    let mut names = request(&root, Scope::Names, "config");
    names.roots = vec![nested, b, a];
    let report = names.run().unwrap();
    assert_eq!(report.matches, 3);
    assert!(report.groups.iter().all(|g| g.matches == 1));
    for group in &report.groups {
        let row = &report.rows[group.rows.start];
        assert_eq!(
            row.source.path.as_ref(),
            Some(&group.root.join("config.log"))
        );
    }
}

fn check_nested_root_spelling(parent: &Path, nested: &Path, restored: &Path) {
    let draft = nested.join("hit.log");
    fs::write(&draft, "disk").unwrap();
    for scope in [Scope::Folders, Scope::Names] {
        let mut req = request(parent, scope, "hit");
        req.roots.push(restored.to_owned());
        req.buffers
            .push(buffer(7, Some(draft.clone()), "hit draft"));
        let report = req.run().unwrap();
        assert_eq!(report.matches, 1);
        assert_eq!(report.groups[0].rows, 0..0);
        assert_eq!(report.groups[1].rows, 0..1);
        assert_eq!(report.groups[1].root, restored);
        assert_eq!(report.rows[0].source.path.as_deref(), Some(draft.as_path()));
        if scope == Scope::Folders {
            assert_eq!(report.extract(), "hit draft");
        }
    }
}

#[test]
fn trailing_separator_does_not_give_nested_hits_to_parent() {
    let tmp = tempfile::tempdir().unwrap();
    let parent = tmp.path().canonicalize().unwrap();
    let nested = parent.join("nested");
    fs::create_dir(&nested).unwrap();
    check_nested_root_spelling(&parent, &nested, &nested.join(""));
}

#[cfg(any(unix, windows))]
#[cfg_attr(
    windows,
    ignore = "requires Windows Developer Mode or symlink creation privileges"
)]
#[test]
fn restored_directory_alias_owns_nested_hits() {
    let tmp = tempfile::tempdir().unwrap();
    let parent = tmp.path().canonicalize().unwrap();
    let nested = parent.join("nested");
    let alias = parent.join("alias");
    fs::create_dir(&nested).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&nested, &alias).unwrap();
    #[cfg(windows)]
    std::os::windows::fs::symlink_dir(&nested, &alias).unwrap();
    check_nested_root_spelling(&parent, &nested, &alias);
}

#[test]
fn sparse_context_keeps_only_neighbors_and_whole_regex_matches() {
    let tmp = tempfile::tempdir().unwrap();
    let mut req = request(tmp.path(), Scope::Open, r"(a)(b)");
    let body = format!("{}前\n末\n中ab ab\n后\n尾\nomit", "未命中\n".repeat(4096));
    req.buffers.push(buffer(3, None, &body));
    req.options.mode = Mode::Regex;
    req.options.context = true;
    let report = req.run().unwrap();
    assert_eq!(report.extract(), "中ab ab");
    assert_eq!(report.rows.len(), 5);
    for (i, line) in ["前", "末", "中ab ab", "后", "尾"].iter().enumerate() {
        let row = &report.rows[i];
        assert_eq!(row.line, *line);
        assert_eq!(row.number, 4097 + i);
        assert_eq!(row.start, body.find(*line).unwrap());
    }
    assert_eq!(report.rows[2].spans, vec![(3..5, 0), (6..8, 0)]);
}

#[test]
fn folder_result_limit_is_shared_across_roots() {
    let tmp = tempfile::tempdir().unwrap();
    let mut req = request(tmp.path(), Scope::Folders, "hit");
    req.roots = ["a", "b"].map(|name| tmp.path().join(name)).into();
    for path in &req.roots {
        fs::create_dir(path).unwrap();
        fs::write(path.join("file.txt"), "hit\n".repeat(3000)).unwrap();
    }
    let report = req.run().unwrap();
    assert!(report.limited);
    assert_eq!(report.matches, 5000);
    assert_eq!(report.groups[0].matches, 3000);
    assert_eq!(report.groups[1].matches, 2000);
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
fn chunked_lines_match_split_terminator_and_borrow_intact_lines() {
    use std::borrow::Cow;
    let stop = AtomicBool::new(false);
    for text in ["", "\n", "\n\n", "中\r\n\n🙂\r尾", "a\n🙂中\n\n"] {
        let expected = text.split_terminator('\n').collect::<Vec<_>>();
        for start in (0..=text.len()).filter(|&i| text.is_char_boundary(i)) {
            for end in (start..=text.len()).filter(|&i| text.is_char_boundary(i)) {
                let chunks = [&text[..start], &text[start..end], &text[end..]];
                let lines = engine::lines(chunks.into_iter(), &stop).collect::<Vec<_>>();
                assert_eq!(lines, expected, "{text:?}, cuts at {start} and {end}");
            }
        }
    }
    let chunks = ["first\npart", "ial\nline", "\nlast"];
    let lines = engine::lines(chunks.into_iter(), &stop).collect::<Vec<_>>();
    assert!(matches!(&lines[0], Cow::Borrowed("first")));
    assert!(matches!(&lines[1], Cow::Owned(line) if line == "partial"));
    assert!(matches!(&lines[2], Cow::Borrowed("line")));
    assert!(matches!(&lines[3], Cow::Borrowed("last")));
}

#[test]
fn cancelling_during_a_chunked_line_discards_it_without_reading_the_tail() {
    let stop = AtomicBool::new(false);
    let mut read = 0;
    let chunks = ["first\nhead", "middle", "end\n"].into_iter().inspect(|_| {
        read += 1;
        if read == 2 {
            stop.store(true, Ordering::Relaxed);
        }
    });
    let lines = engine::lines(chunks, &stop).collect::<Vec<_>>();
    assert_eq!(lines, ["first"]);
    assert_eq!(read, 2);
}

#[test]
fn editor_regex_receives_complete_lines_with_original_offsets_and_context() {
    let tmp = tempfile::tempdir().unwrap();
    let mut req = request(tmp.path(), Scope::Open, r"^始a+中🙂b+終\r$");
    req.options.mode = Mode::Regex;
    req.options.context = true;
    let prefix = "前文".repeat(1500);
    let hit = format!("始{}中🙂{}終\r", "a".repeat(8192), "b".repeat(8192));
    let body = format!("omit\n{prefix}\n\n{hit}\n{hit}extra\n末行\n");
    let live = buffer(1, None, &body);
    assert!(live.body.as_ref().unwrap().chunks().count() > 4);
    req.buffers.push(live);
    let report = req.run().unwrap();
    assert_eq!(report.matches, 1);
    assert_eq!(report.extract(), hit);
    assert_eq!(report.rows.len(), 5);
    let mut start = "omit\n".len();
    for (i, line) in body.split_terminator('\n').skip(1).enumerate() {
        let row = &report.rows[i];
        assert_eq!(
            (row.number, row.start, row.line.as_str()),
            (i + 2, start, line)
        );
        start += line.len() + 1;
    }
    assert_eq!(report.rows[2].spans, vec![(0..hit.len(), 0)]);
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
fn stop_after_first_batch_skips_remaining_lines_and_later_buffers() {
    let tmp = tempfile::tempdir().unwrap();
    let mut req = request(tmp.path(), Scope::Open, "hit");
    req.buffers.push(buffer(1, None, "hit one\nhit two"));
    req.buffers.push(buffer(2, None, "hit three"));
    let stop = req.cancelled.clone();
    let mut report = Report::default();
    let tail = req
        .stream(|batch| {
            report.append(batch);
            assert_eq!(report.extract(), "hit one");
            stop.store(true, Ordering::Relaxed);
        })
        .unwrap();
    report.append(tail);
    assert!(stop.load(Ordering::Relaxed));
    assert_eq!(report.extract(), "hit one");
    assert_eq!(report.rows.len(), 1);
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

    fn multi_folder_search(cx: &mut TestAppContext) -> (tempfile::TempDir, Fixture) {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let dirs = ["a", "b"].map(|name| root.join(name));
        for (i, path) in dirs.iter().enumerate() {
            fs::create_dir(path).unwrap();
            fs::write(path.join("entry.txt"), format!("{i} entry")).unwrap();
        }
        let mut layout = Layout::default();
        layout.set_folder_roots(
            dirs.map(|path| session::FolderRoot {
                path,
                ..Default::default()
            })
            .into(),
        );
        let app = Fixture::restore(cx, layout, Document::default(), Some("draft".into()));
        cx.simulate_window_resize(app.window.into(), size(px(400.), px(370.)));
        app.render(cx);
        app.shortcut(cx, "shift-f");
        app.input(cx, "entry");
        cx.update_window(app.window.into(), |_, w, cx| w.click("all-folders", cx))
            .unwrap();
        (temp, app)
    }

    fn wait_for_results(app: &Fixture, cx: &mut TestAppContext) {
        cx.executor().advance_clock(Duration::from_millis(280));
        cx.run_until_parked();
        app.render(cx);
    }

    fn recall(app: &Fixture, cx: &mut TestAppContext) {
        cx.update_window(app.window.into(), |_, w, cx| {
            app.view.update(cx, |s, cx| s.recall_explore(w, cx));
        })
        .unwrap();
        app.render(cx);
    }

    #[gpui_kit::test]
    fn large_export_only_writes_or_opens_on_a_ready_click(cx: &mut TestAppContext) {
        // Split the line in the middle of a multibyte character at 64 KiB.
        let expected = format!("hit {}\nhit two", "中🙂".repeat(9600));
        let body = format!("before\n{expected}\nafter");
        let app = Fixture::new(cx, &body);
        app.shortcut(cx, "shift-f");
        app.input(cx, "hit");
        cx.update_window(app.window.into(), |_, w, cx| w.click("explore-context", cx))
            .unwrap();
        wait_for_results(&app, cx);
        let copy = |cx: &mut TestAppContext| {
            cx.update_window(app.window.into(), |_, w, cx| {
                app.view.update(cx, |s, cx| {
                    let panel = s.explore.panel.as_ref().unwrap();
                    assert_eq!(panel.report.rows.len(), 4);
                    assert!(matches!(&panel.export, Export::Ready(text) if text == &expected));
                    s.collect_lines(false, w, cx);
                    assert_eq!(cx.read_from_clipboard().unwrap().text().unwrap(), expected);
                    assert!(matches!(
                        s.explore.panel.as_ref().unwrap().export,
                        Export::Preparing { .. }
                    ));
                    cx.write_to_clipboard(ClipboardItem::new_string("later".into()));
                    s.collect_lines(false, w, cx);
                    s.collect_lines(true, w, cx);
                });
            })
            .unwrap();
            cx.run_until_parked();
            cx.update(|cx| {
                assert_eq!(cx.read_from_clipboard().unwrap().text().unwrap(), "later");
                assert_eq!(app.view.read(cx).tabs.len(), 1);
            });
        };
        copy(cx);
        copy(cx);
        cx.update_window(app.window.into(), |_, w, cx| {
            app.view.update(cx, |s, cx| {
                s.collect_lines(true, w, cx);
                assert!(matches!(
                    s.explore.saved.as_ref().unwrap().export,
                    Export::Inline
                ));
            });
        })
        .unwrap();
        assert_eq!(app.text(cx), expected);
        recall(&app, cx);
        cx.run_until_parked();
        cx.update(|cx| {
            let panel = app.view.read(cx).explore.panel.as_ref().unwrap();
            assert!(matches!(&panel.export, Export::Ready(text) if text == &expected));
        });
    }

    #[gpui_kit::test]
    fn short_row_export_is_revoked_on_exclusion_stash_and_source_change(cx: &mut TestAppContext) {
        let first = "hit one\n".repeat(520);
        let second = "hit two\n".repeat(520);
        let app = Fixture::new(cx, &first);
        app.shortcut(cx, "n");
        app.input(cx, &second);
        app.shortcut(cx, "shift-f");
        app.input(cx, "hit");
        wait_for_results(&app, cx);
        let pending = |panel: &Panel| {
            let Export::Preparing { ticket, .. } = &panel.export else {
                panic!("expected pending export");
            };
            Arc::downgrade(ticket)
        };
        cx.update_window(app.window.into(), |_, w, cx| {
            app.view.update(cx, |s, cx| {
                let panel = s.explore.panel.as_mut().unwrap();
                assert!(matches!(panel.export, Export::Ready(_)));
                let source = panel.source_at(0).unwrap().clone();
                panel.prepare_export(cx);
                let old = pending(panel);
                s.exclude_file(0, &source, w, cx);
                assert!(old.upgrade().is_none());
            });
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(app.window.into(), |_, w, cx| {
            app.view.update(cx, |s, cx| {
                let panel = s.explore.panel.as_mut().unwrap();
                assert!(matches!(&panel.export, Export::Ready(text) if text == second.trim_end()));
                panel.prepare_export(cx);
                let old = pending(panel);
                s.dismiss_explore(w, cx);
                assert!(old.upgrade().is_none());
            });
        })
        .unwrap();
        app.render(cx);
        app.input(cx, "edited ");
        recall(&app, cx);
        cx.run_until_parked();
        cx.update(|cx| {
            let panel = app.view.read(cx).explore.panel.as_ref().unwrap();
            assert_eq!(panel.report.matches, 0);
            assert!(matches!(panel.export, Export::Inline));
        });
    }

    #[gpui_kit::test]
    fn large_export_ignores_context_and_releases_on_new_query(cx: &mut TestAppContext) {
        let body = format!("{}\nhit", "other ".repeat(12000));
        let app = Fixture::new(cx, &body);
        app.shortcut(cx, "shift-f");
        app.input(cx, "hit");
        cx.update_window(app.window.into(), |_, w, cx| w.click("explore-context", cx))
            .unwrap();
        wait_for_results(&app, cx);
        cx.update(|cx| {
            let panel = app.view.read(cx).explore.panel.as_ref().unwrap();
            assert_eq!(panel.report.rows.len(), 2);
            assert!(matches!(panel.export, Export::Inline));
        });
        cx.update_window(app.window.into(), |_, w, cx| {
            let query = app
                .view
                .read(cx)
                .explore
                .panel
                .as_ref()
                .unwrap()
                .query
                .clone();
            query.update(cx, |q, cx| q.set_value("other", w, cx));
        })
        .unwrap();
        wait_for_results(&app, cx);
        cx.update_window(app.window.into(), |_, w, cx| {
            app.view.update(cx, |s, cx| {
                let panel = s.explore.panel.as_mut().unwrap();
                assert!(matches!(panel.export, Export::Ready(_)));
                panel.prepare_export(cx);
                panel.query.update(cx, |q, cx| q.set_value("hit", w, cx));
            });
        })
        .unwrap();
        wait_for_results(&app, cx);
        cx.update(|cx| {
            let panel = app.view.read(cx).explore.panel.as_ref().unwrap();
            assert_eq!(panel.report.extract(), "hit");
            assert!(matches!(panel.export, Export::Inline));
        });
    }

    #[gpui_kit::test]
    fn enter_starts_at_first_match_after_leading_context(cx: &mut TestAppContext) {
        let app = Fixture::new(cx, "context\nhit\nend");
        app.shortcut(cx, "shift-f");
        app.input(cx, "hit");
        cx.update_window(app.window.into(), |_, w, cx| w.click("explore-context", cx))
            .unwrap();
        wait_for_results(&app, cx);
        app.key(cx, "enter");
        assert_eq!(app.selections(cx), vec![8..11]);
    }

    #[gpui_kit::test]
    fn recall_steps_inside_lines_across_drafts_and_back(cx: &mut TestAppContext) {
        let app = Fixture::new(cx, "hit x hit\nx\nhit");
        app.shortcut(cx, "n");
        app.input(cx, "second hit");
        app.shortcut(cx, "shift-f");
        app.input(cx, "hit");
        cx.update_window(app.window.into(), |_, w, cx| w.click("explore-context", cx))
            .unwrap();
        wait_for_results(&app, cx);
        let token = cx.update(|cx| {
            let panel = app.view.read(cx).explore.panel.as_ref().unwrap();
            assert_eq!(
                panel.rows[0],
                ResultRow::File {
                    first: 0,
                    matches: 2
                }
            );
            assert_eq!(panel.selected, 1);
            panel.cancelled.clone()
        });
        app.key(cx, "enter");
        assert_eq!(app.selections(cx), vec![0..3]);
        // The next match on the same line precedes the next matching line.
        app.key(cx, "f4");
        assert_eq!(app.selections(cx), vec![6..9]);
        app.key(cx, "f4");
        assert_eq!(app.selections(cx), vec![12..15]);
        app.key(cx, "f4");
        assert_eq!(app.text(cx), "second hit");
        assert_eq!(app.selections(cx), vec![7..10]);
        app.key(cx, "f4");
        assert_eq!(app.selections(cx), vec![0..3]);
        app.key(cx, "shift-f4");
        assert_eq!(app.selections(cx), vec![7..10]);
        app.shortcut(cx, "shift-f");
        cx.update_window(app.window.into(), |_, w, cx| w.click("explore-return", cx))
            .unwrap();
        app.render(cx);
        cx.update(|cx| {
            let panel = app.view.read(cx).explore.panel.as_ref().unwrap();
            assert!(Arc::ptr_eq(&token, &panel.cancelled));
            assert!(panel.options.context && panel.job.is_none());
            assert_eq!(panel.options.query, "hit");
            assert_eq!(panel.rows[panel.selected], ResultRow::Hit(3));
        });
        app.key(cx, "shift-f4");
        assert_eq!(app.selections(cx), vec![12..15]);
        recall(&app, cx);
        cx.update_window(app.window.into(), |_, w, cx| w.click("explore-clear", cx))
            .unwrap();
        cx.update(|cx| {
            let search = &app.view.read(cx).explore;
            assert!(search.saved.is_none() && !search.visible());
        });
    }

    #[gpui_kit::test]
    fn recalled_file_fold_exclusion_and_refresh_do_not_modify_documents(cx: &mut TestAppContext) {
        let app = Fixture::new(cx, "hello\nhello");
        app.shortcut(cx, "n");
        app.input(cx, "next hello");
        app.shortcut(cx, "shift-f");
        app.input(cx, "hello");
        wait_for_results(&app, cx);
        app.key(cx, "up");
        app.key(cx, "enter");
        app.key(cx, "escape");
        app.key(cx, "f4");
        assert_eq!(app.text(cx), "next hello");
        assert_eq!(app.selections(cx), vec![5..10]);
        recall(&app, cx);
        cx.update(|cx| {
            let panel = app.view.read(cx).explore.panel.as_ref().unwrap();
            assert_eq!(panel.rows.len(), 2);
            assert!(panel.folded_files.contains(&0));
            assert_eq!(panel.report.extract(), "hello\nhello\nnext hello");
        });
        cx.update_window(app.window.into(), |_, w, cx| {
            w.click(("exclude-file", 0usize), cx)
        })
        .unwrap();
        app.render(cx);
        cx.update(|cx| {
            let panel = app.view.read(cx).explore.panel.as_ref().unwrap();
            assert_eq!(panel.report.matches, 1);
            assert_eq!(panel.report.extract(), "next hello");
            assert_eq!(panel.rows, [ResultRow::Hit(0)]);
            assert_eq!(panel.visited, Some((0, 0)));
        });
        cx.update_window(app.window.into(), |_, w, cx| w.click("explore-reload", cx))
            .unwrap();
        wait_for_results(&app, cx);
        app.key(cx, "enter");
        assert_eq!(app.text(cx), "hello\nhello");
        app.input(cx, "edited");
        recall(&app, cx);
        cx.update(|cx| {
            let panel = app.view.read(cx).explore.panel.as_ref().unwrap();
            assert!(panel.note.is_some());
            assert_eq!(panel.report.extract(), "next hello");
        });
        app.key(cx, "escape");
        assert_eq!(app.text(cx), "edited\nhello");
    }

    #[gpui_kit::test]
    fn removing_one_result_rebases_later_groups_and_invalidates_hidden_roots(
        cx: &mut TestAppContext,
    ) {
        let (_temp, app) = multi_folder_search(cx);
        wait_for_results(&app, cx);
        cx.update_window(app.window.into(), |_, w, cx| {
            w.click(("exclude-file", 1usize), cx)
        })
        .unwrap();
        cx.update(|cx| {
            let panel = app.view.read(cx).explore.panel.as_ref().unwrap();
            assert_eq!(panel.report.groups[0].rows, 0..0);
            assert_eq!(panel.report.groups[0].matches, 0);
            assert_eq!(panel.report.groups[1].rows, 0..1);
            assert_eq!(panel.report.groups[1].matches, 1);
            assert_eq!(panel.report.extract(), "1 entry");
        });
        app.key(cx, "escape");
        cx.update(|cx| app.view.update(cx, |s, cx| s.close_folder(cx)));
        recall(&app, cx);
        cx.update(|cx| {
            let panel = app.view.read(cx).explore.panel.as_ref().unwrap();
            assert!(panel.rows.is_empty() && panel.note.is_some());
            assert!(!matches!(panel.choice, FolderChoice::All));
        });
    }

    #[gpui_kit::test]
    fn quick_path_reuses_active_tab_and_one_based_utf16_positions(cx: &mut TestAppContext) {
        let app = Fixture::new(cx, "scratch");
        let path = app
            ._home
            .path()
            .canonicalize()
            .unwrap()
            .join("position.txt");
        fs::write(&path, "abc\n中🙂xy").unwrap();
        for (target, expected) in [((2, 4), 11), ((1, 2), 1), ((999, 999), 13)] {
            cx.update_window(app.window.into(), |_, w, cx| {
                app.view.update(cx, |s, cx| {
                    s.open_quick_path(path.clone(), Some(target), w, cx)
                });
            })
            .unwrap();
            cx.run_until_parked();
            assert_eq!(app.selections(cx), vec![expected..expected]);
            cx.update(|cx| assert_eq!(app.view.read(cx).tabs.len(), 2));
        }
    }

    #[gpui_kit::test]
    fn streaming_groups_a_continuing_file_without_moving_the_selected_hit(cx: &mut TestAppContext) {
        for (body, matches) in [("entry\nmore entry", 2), ("entry\ncontext", 1)] {
            let (temp, app) = multi_folder_search(cx);
            let root = temp.path().canonicalize().unwrap();
            let mut req = request(&root, Scope::Folders, "entry");
            req.roots = vec![root.join("a"), root.join("b")];
            req.options.context = true;
            fs::write(root.join("a/entry.txt"), body).unwrap();
            let mut batches = vec![];
            let tail = req.stream(|batch| batches.push(batch)).unwrap();
            let mut batches = batches.into_iter().chain([tail]);
            cx.update(|cx| {
                app.view.update(cx, |s, _| {
                    let panel = s.explore.panel.as_mut().unwrap();
                    panel.append(batches.next().unwrap());
                    assert_eq!(panel.rows, [ResultRow::Folder(0), ResultRow::Hit(0)]);
                    assert_eq!(panel.selected, 1);
                    for batch in batches {
                        panel.append(batch);
                    }
                    assert_eq!(
                        panel.rows,
                        [
                            ResultRow::Folder(0),
                            ResultRow::File { first: 0, matches },
                            ResultRow::Hit(0),
                            ResultRow::Hit(1),
                            ResultRow::Folder(1),
                            ResultRow::Hit(2),
                        ]
                    );
                    assert_eq!(panel.selected, 2);
                    assert_eq!(panel.row_index(1, ResultRow::Hit(0)), Some(2));
                    assert_eq!(panel.report.matches, matches + 1);
                })
            });
        }
    }

    #[gpui_kit::test]
    fn a_folded_streaming_file_keeps_its_header_and_updates_the_count(cx: &mut TestAppContext) {
        let (temp, app) = multi_folder_search(cx);
        let root = temp.path().canonicalize().unwrap();
        let mut req = request(&root, Scope::Folders, "entry");
        req.roots = vec![root.join("a"), root.join("b")];
        req.options.context = true;
        fs::write(root.join("a/entry.txt"), "before\nentry\nextra entry").unwrap();
        let mut batches = vec![];
        let tail = req.stream(|batch| batches.push(batch)).unwrap();
        let mut batches = batches.into_iter().chain([tail]);
        cx.update_window(app.window.into(), |_, w, cx| {
            app.view.update(cx, |s, cx| {
                let panel = s.explore.panel.as_mut().unwrap();
                panel.append(batches.next().unwrap());
                assert_eq!(panel.selected, 3);
                let header = panel.rows[1];
                assert_eq!(
                    header,
                    ResultRow::File {
                        first: 0,
                        matches: 1
                    }
                );
                s.choose_result(1, w, cx);
                let panel = s.explore.panel.as_mut().unwrap();
                for batch in batches {
                    panel.append(batch);
                }
                assert_eq!(panel.selected, 1);
                assert_eq!(panel.row_index(1, header), Some(1));
                assert_eq!(
                    panel.rows,
                    [
                        ResultRow::Folder(0),
                        ResultRow::File {
                            first: 0,
                            matches: 2
                        },
                        ResultRow::Folder(1),
                        ResultRow::Hit(3),
                    ]
                );
                assert_eq!(panel.report.extract(), "entry\nextra entry\n1 entry");
            })
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn opening_a_streamed_hit_retains_only_the_prefix_until_refresh(cx: &mut TestAppContext) {
        let (temp, app) = multi_folder_search(cx);
        let root = temp.path().canonicalize().unwrap();
        let mut req = request(&root, Scope::Folders, "entry");
        req.roots = vec![root.join("a"), root.join("b")];
        let mut first = None;
        req.stream(|batch| {
            first.get_or_insert(batch);
        })
        .unwrap();
        cx.update_window(app.window.into(), |_, w, cx| {
            app.view.update(cx, |s, cx| {
                let panel = s.explore.panel.as_mut().unwrap();
                panel.append(first.unwrap());
                let token = panel.cancelled.clone();
                s.choose_result(1, w, cx);
                let saved = s.explore.saved.as_ref().unwrap();
                assert!(!saved.current(&token));
                assert!(!saved.complete());
                assert_eq!(saved.visited, Some((0, 0)));
            })
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(app.text(cx), "0 entry");
        recall(&app, cx);
        cx.update_window(app.window.into(), |_, w, cx| {
            app.view.update(cx, |s, cx| {
                s.collect_lines(true, w, cx);
                let panel = s.explore.panel.as_ref().unwrap();
                assert_eq!(panel.report.extract(), "0 entry");
                s.run_explore(cx);
            })
        })
        .unwrap();
        wait_for_results(&app, cx);
        cx.update(|cx| {
            let panel = app.view.read(cx).explore.panel.as_ref().unwrap();
            assert!(panel.complete());
            assert_eq!(panel.report.matches, 2);
        });
    }

    #[gpui_kit::test]
    fn batches_keep_a_collapsed_group_selected_and_block_partial_exports(cx: &mut TestAppContext) {
        let (temp, app) = multi_folder_search(cx);
        let root = temp.path().canonicalize().unwrap();
        let mut req = request(&root, Scope::Folders, "entry");
        req.roots = vec![root.join("a"), root.join("b")];
        fs::write(root.join("a/entry.txt"), "0 entry\nextra entry").unwrap();
        let mut batches = vec![];
        let tail = req.stream(|batch| batches.push(batch)).unwrap();
        batches.push(tail);
        let mut batches = batches.into_iter();
        cx.update_window(app.window.into(), |_, w, cx| {
            app.view.update(cx, |s, cx| {
                // Deliver the prefix while the real request is still debounced.
                let panel = s.explore.panel.as_mut().unwrap();
                assert!(panel.job.is_some());
                panel.append(batches.next().unwrap());
                assert_eq!(panel.selected, 1);
                assert_eq!(panel.report.matches, 1);
                s.collect_lines(true, w, cx);
                assert!(s.explore.visible());
                s.choose_result(0, w, cx);
                let panel = s.explore.panel.as_mut().unwrap();
                for batch in batches {
                    panel.append(batch);
                }
                assert_eq!(panel.selected, 0);
                assert_eq!(
                    panel.rows,
                    [
                        ResultRow::Folder(0),
                        ResultRow::Folder(1),
                        ResultRow::Hit(2)
                    ]
                );
                assert_eq!(panel.report.extract(), "0 entry\nextra entry\n1 entry");
                let token = panel.cancelled.clone();
                panel.cancel();
                assert!(!panel.current(&token));
                assert!(!panel.complete());
                s.collect_lines(true, w, cx);
                assert!(s.explore.visible());
                assert_eq!(s.tabs.len(), 1);
            })
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn all_folders_switches_modes_and_jumps_past_collapsed_matches(cx: &mut TestAppContext) {
        let (_temp, app) = multi_folder_search(cx);
        wait_for_results(&app, cx);
        for scope in ["scope-names", "scope-folders"] {
            cx.update_window(app.window.into(), |_, w, cx| w.click(scope, cx))
                .unwrap();
            wait_for_results(&app, cx);
            cx.update(|cx| {
                let panel = app.view.read(cx).explore.panel.as_ref().unwrap();
                assert_eq!(panel.report.matches, 2);
                assert_eq!(panel.selected, 1);
                assert_eq!(
                    panel.rows,
                    [
                        ResultRow::Folder(0),
                        ResultRow::Hit(0),
                        ResultRow::Folder(1),
                        ResultRow::Hit(1),
                    ]
                );
            });
        }
        app.key(cx, "up");
        app.key(cx, "enter");
        cx.update(|cx| {
            let panel = app.view.read(cx).explore.panel.as_ref().unwrap();
            assert_eq!(
                panel.rows,
                [
                    ResultRow::Folder(0),
                    ResultRow::Folder(1),
                    ResultRow::Hit(1)
                ]
            );
            assert_eq!(panel.report.extract(), "0 entry\n1 entry");
        });
        app.key(cx, "down");
        app.key(cx, "down");
        app.key(cx, "enter");
        cx.run_until_parked();
        assert_eq!(app.text(cx), "1 entry");
        assert_eq!(app.selections(cx), vec![2..7]);
    }

    #[gpui_kit::test]
    fn all_folders_can_return_to_default_or_use_a_temporary_folder(cx: &mut TestAppContext) {
        let (temp, app) = multi_folder_search(cx);
        wait_for_results(&app, cx);
        let root = temp.path().canonicalize().unwrap();
        let other = root.join("other");
        fs::create_dir(&other).unwrap();
        fs::write(other.join("entry.txt"), "temporary entry").unwrap();
        for action in ["all-folders", "reset-folder"] {
            if action == "reset-folder" {
                cx.update(|cx| {
                    app.view.update(cx, |s, cx| {
                        s.explore.panel.as_mut().unwrap().choice =
                            FolderChoice::Custom(other.clone());
                        s.run_explore(cx);
                    })
                });
                wait_for_results(&app, cx);
                cx.update(|cx| {
                    let s = app.view.read(cx);
                    assert_eq!(
                        s.explore.panel.as_ref().unwrap().report.extract(),
                        "temporary entry"
                    );
                    assert_eq!(s.root_paths(), [root.join("a"), root.join("b")]);
                });
            }
            cx.update_window(app.window.into(), |_, w, cx| w.click(action, cx))
                .unwrap();
            wait_for_results(&app, cx);
            cx.update(|cx| {
                let panel = app.view.read(cx).explore.panel.as_ref().unwrap();
                assert_eq!(panel.report.extract(), "0 entry");
                assert_eq!(panel.rows, [ResultRow::Hit(0)]);
            });
        }
    }

    #[gpui_kit::test]
    fn folder_changes_revoke_pending_search_but_tree_expansions_do_not(cx: &mut TestAppContext) {
        let (_temp, app) = multi_folder_search(cx);
        cx.update(|cx| {
            app.view.update(cx, |s, cx| {
                let panel = s.explore.panel.as_ref().unwrap();
                assert!(matches!(panel.choice, FolderChoice::All));
                let token = panel.cancelled.clone();
                s.explore_roots_changed(cx);
                assert!(!token.load(Ordering::Relaxed));
                s.close_folder(cx);
                assert!(token.load(Ordering::Relaxed));
            });
        });
        wait_for_results(&app, cx);
        cx.update(|cx| {
            let panel = app.view.read(cx).explore.panel.as_ref().unwrap();
            assert!(panel.report.groups.is_empty() && panel.rows.is_empty());
            assert!(panel.note.is_some() && panel.job.is_none());
            assert!(panel.folder().is_none());
        });
    }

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
    fn search_preserves_selected_and_pasted_tsv_fields(cx: &mut TestAppContext) {
        let app = Fixture::new(cx, "A\tB\nAB\nB\tA\nBA");
        cx.update(|cx| {
            let e = app.view.read(cx).tabs[0].editor.clone();
            e.update(cx, |s, cx| s.set_selected_range(0..3, cx));
        });
        app.shortcut(cx, "shift-f");
        wait_for_results(&app, cx);
        cx.update(|cx| {
            let p = app.view.read(cx).explore.panel.as_ref().unwrap();
            assert_eq!(p.query.read(cx).value().as_ref(), "A\tB");
            assert_eq!(p.report.extract(), "A\tB");
            cx.write_to_clipboard(ClipboardItem::new_string("B\tA".into()));
        });
        app.shortcut(cx, "a");
        app.shortcut(cx, "v");
        wait_for_results(&app, cx);
        cx.update(|cx| {
            let p = app.view.read(cx).explore.panel.as_ref().unwrap();
            assert_eq!(p.report.extract(), "B\tA");
        });
        app.key(cx, "enter");
        assert_eq!(app.selections(cx), vec![7..10]);
    }

    #[gpui_kit::test]
    fn multiline_and_oversize_queries_revoke_previous_results(cx: &mut TestAppContext) {
        let app = Fixture::new(cx, "found");
        app.shortcut(cx, "shift-f");
        for invalid in ["two\nlines".to_owned(), "a".repeat(4097)] {
            app.shortcut(cx, "a");
            app.input(cx, "found");
            wait_for_results(&app, cx);
            cx.update(|cx| {
                let p = app.view.read(cx).explore.panel.as_ref().unwrap();
                assert_eq!(p.report.matches, 1);
            });
            app.shortcut(cx, "a");
            app.input(cx, &invalid);
            cx.update(|cx| {
                let p = app.view.read(cx).explore.panel.as_ref().unwrap();
                assert!(p.invalid_query && p.job.is_none() && p.report.rows.is_empty());
            });
        }
    }

    #[gpui_kit::test]
    fn escape_from_explore_buttons_restores_editor_focus(cx: &mut TestAppContext) {
        let app = Fixture::new(cx, "start");
        for key in ["tab", "shift-tab"] {
            app.shortcut(cx, "shift-f");
            app.input(cx, "start");
            wait_for_results(&app, cx);
            app.key(cx, key);
            cx.update_window(app.window.into(), |_, w, cx| {
                let p = app.view.read(cx).explore.panel.as_ref().unwrap();
                assert!(p.focus.contains_focused(w, cx));
                assert!(!p.query.focus_handle(cx).is_focused(w));
                assert!(!p.filter.focus_handle(cx).is_focused(w));
            })
            .unwrap();
            app.key(cx, "escape");
            cx.update_window(app.window.into(), |_, w, cx| {
                let s = app.view.read(cx);
                assert!(!s.explore.visible());
                assert!(s.tabs[0].editor.focus_handle(cx).is_focused(w));
            })
            .unwrap();
        }
    }

    #[gpui_kit::test]
    fn explore_cycles_both_directions_before_jumping_to_editor(cx: &mut TestAppContext) {
        let app = Fixture::new(cx, "original");
        app.shortcut(cx, "shift-f");
        app.input(cx, "original");
        wait_for_results(&app, cx);
        for key in ["tab", "shift-tab"] {
            let mut visited_filter = false;
            let mut returned = false;
            for _ in 0..40 {
                app.key(cx, key);
                returned = cx
                    .update_window(app.window.into(), |_, w, cx| {
                        let s = app.view.read(cx);
                        let p = s.explore.panel.as_ref().unwrap();
                        assert!(p.focus.contains_focused(w, cx), "{key} left the dialog");
                        assert!(!s.tabs[0].editor.focus_handle(cx).is_focused(w));
                        visited_filter |= p.filter.focus_handle(cx).is_focused(w);
                        p.query.focus_handle(cx).is_focused(w)
                    })
                    .unwrap();
                if returned {
                    break;
                }
            }
            assert!(visited_filter && returned, "{key} did not complete a cycle");
        }
        app.key(cx, "tab");
        app.key(cx, "f4");
        cx.update_window(app.window.into(), |_, w, cx| {
            let s = app.view.read(cx);
            assert!(!s.explore.visible());
            assert!(s.tabs[0].editor.focus_handle(cx).is_focused(w));
        })
        .unwrap();
        assert_eq!(app.selections(cx), vec![0..8]);
        assert_eq!(app.text(cx), "original");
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
        for key in [
            "tab",
            "shift-tab",
            "enter",
            "escape",
            "backspace",
            "space",
            "2",
            "f4",
            "shift-f4",
        ] {
            app.key(cx, key);
            cx.update_window(app.window.into(), |_, w, cx| {
                assert!(field.focus_handle(cx).is_focused(w), "{key}");
            })
            .unwrap();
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

#[test]
fn first_match_after_highlight_limit_still_counts_and_reports_truncation() {
    let temp = tempfile::tempdir().unwrap();
    let lines = engine::MAX_MARKS / 128;
    let body = format!("{}\n", "a".repeat(128)).repeat(lines);
    for suffix in ["", "a"] {
        let mut req = request(temp.path(), Scope::Lines, "a");
        req.buffers
            .push(buffer(1, None, &format!("{body}{suffix}")));
        let report = req.run().unwrap();
        assert_eq!(report.matches, lines + suffix.len());
        assert_eq!(report.marks_limited, !suffix.is_empty());
        assert!(!report.limited);
        assert_eq!(report.matching().count(), report.matches);
    }
}

#[test]
fn keyword_search_preserves_literal_tabs_at_both_edges() {
    let dir = tempfile::tempdir().unwrap();
    for query in ["\tB|absent", "absent | A\t ", " \t ", " A\tB "] {
        let mut req = request(dir.path(), Scope::Lines, query);
        req.options.mode = Mode::Keywords;
        req.buffers.push(buffer(1, None, "AB\nA\tB\n"));
        assert_eq!(req.run().unwrap().extract(), "A\tB", "{query:?}");
    }
}
