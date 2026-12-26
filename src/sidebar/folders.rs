//! Ordered changes to the root list, separate from individual listing jobs.
use super::*;

pub(super) struct Batch {
    token: u64,
    replace: bool,
    ready: Option<Vec<PathBuf>>,
    removed: HashSet<String>,
}

impl Tree {
    pub(crate) fn root_for_file(&self, path: &Path) -> Option<&Path> {
        self.containing(path).map(|i| self.roots[i].path.as_path())
    }

    fn begin(&mut self, replace: bool) -> u64 {
        if replace {
            self.batches.clear();
        }
        let token = self.next();
        self.batches.push_back(Batch {
            token,
            replace,
            ready: None,
            removed: HashSet::new(),
        });
        token
    }

    // Canonical paths are the common case. The display prefix can still
    // differ for a restored Windows path that has not been listed yet.
    fn containing(&self, file: &Path) -> Option<usize> {
        let path = storage::path_key(file);
        self.roots
            .iter()
            .enumerate()
            .filter(|(_, r)| Path::new(&path).starts_with(storage::path_key(&r.path)))
            .max_by_key(|(_, r)| r.path.components().count())
            .map(|(i, _)| i)
    }
}

impl Workspace {
    pub(crate) fn pick_folder(&mut self, w: &mut Window, cx: &mut Cx) {
        self.folder_dialog(true, w, cx)
    }

    pub(crate) fn add_folder(&mut self, w: &mut Window, cx: &mut Cx) {
        self.folder_dialog(false, w, cx)
    }

    pub(crate) fn open_history_root(&mut self, path: PathBuf, w: &mut Window, cx: &mut Cx) {
        if !self.composing(cx) && !self.native_dialog {
            self.choose_folders(vec![path], true, w, cx);
        }
    }

    fn folder_dialog(&mut self, replace: bool, w: &mut Window, cx: &mut Cx) {
        // prompt_for_paths starts immediately, before show_dialog polls it.
        if self.native_dialog || self.loading || self.composing(cx) {
            return;
        }
        let title = if replace {
            self.tr("打开文件夹", "Open folders")
        } else {
            self.tr("添加文件夹", "Add folders")
        };
        // Windows handles Enter inside the Shell list before OnFileOk. Give
        // both OK buttons the same native mnemonic to confirm multiple folders
        // directly from the list, without intercepting any dialog input.
        #[cfg(windows)]
        let prompt = if replace {
            self.tr("打开文件夹(&O)", "&Open folders")
        } else {
            self.tr("添加文件夹(&O)", "Add f&olders")
        };
        #[cfg(not(windows))]
        let prompt = title;
        let dialog = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: true,
            prompt: Some(prompt.into()),
        });
        self.show_dialog(w, cx, dialog, move |s, picked, w, cx| match picked {
            Ok(Ok(Some(paths))) => s.choose_folders(paths, replace, w, cx),
            Ok(Ok(None)) => {}
            Ok(Err(error)) => s.warn(format!("{title} · {error}"), cx),
            Err(_) => s.warn(
                s.tr("无法选择文件夹。", "Could not select folders.").into(),
                cx,
            ),
        });
    }

    pub(crate) fn drop_paths(&mut self, paths: Vec<PathBuf>, w: &mut Window, cx: &mut Cx) {
        self.receive_paths(paths, false, true, w, cx);
    }

    pub(super) fn choose_folders(
        &mut self,
        paths: Vec<PathBuf>,
        replace: bool,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        self.receive_paths(paths, replace, false, w, cx);
    }

    fn receive_paths(
        &mut self,
        paths: Vec<PathBuf>,
        replace: bool,
        mixed: bool,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        if self.loading || paths.is_empty() {
            return;
        }
        let token = self.tree.begin(replace);
        let pending = self.pending_save.clone();
        // A rename in progress might invalidate a just-probed path before
        // its root is installed. Keep the request's original position in the
        // queue, including cancellation or removal while we wait.
        if self.file_action {
            return self.when_ui_ready(w, cx, move |s, w, cx| {
                s.probe_paths(token, paths, mixed, pending, w, cx)
            });
        }
        self.probe_paths(token, paths, mixed, pending, w, cx);
    }

    fn probe_paths(
        &mut self,
        token: u64,
        paths: Vec<PathBuf>,
        mixed: bool,
        pending: Option<PathBuf>,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        let invalid = self.invalid_folder_name();
        let task = cx.background_spawn(async move {
            let mut roots = Vec::new();
            let mut files = Vec::new();
            let mut seen = HashSet::new();
            let mut failures = Vec::new();
            for path in paths {
                if mixed && !path.is_dir() {
                    files.push(path);
                    continue;
                }
                // Probe access before replacing anything. Enumerate children
                // separately, only for roots that actually need a listing.
                match canonical_folder(&path, invalid)
                    .and_then(|p| fs::read_dir(&p).map(|_| p).map_err(|e| e.to_string()))
                {
                    Ok(p) => {
                        if seen.insert(storage::path_key(&p)) {
                            roots.push(p);
                        }
                    }
                    Err(e) => failures.push(format!("{} · {e}", menus::display_path(&path))),
                }
            }
            (roots, files, failures)
        });
        cx.spawn_in(w, async move |weak, cx| {
            let (roots, files, failures) = task.await;
            let _ = weak.update_in(cx, |s, w, cx| {
                // Files use the normal save reservation, IME and tab pipeline.
                // Closing the tree cannot revoke a dropped file.
                if !files.is_empty() {
                    s.open_requested(files, pending.into_iter().collect(), w, cx);
                }
                if let Some(batch) = s.tree.batches.iter_mut().find(|b| b.token == token) {
                    batch.ready = Some(roots);
                    if !failures.is_empty() {
                        s.warn(
                            format!(
                                "{} ({}) · {}",
                                s.tr("无法打开文件夹", "Could not open folders"),
                                failures.len(),
                                failures[0]
                            ),
                            cx,
                        );
                    }
                    s.apply_folders(cx);
                }
            });
        })
        .detach();
    }

    // Appends commit in input order even if a slower device finishes last.
    // A replacement or Close All invalidates all older uncommitted requests.
    fn apply_folders(&mut self, cx: &mut Cx) {
        while self.tree.batches.front().is_some_and(|b| b.ready.is_some()) {
            let Some(Batch {
                replace,
                ready: Some(mut paths),
                removed,
                ..
            }) = self.tree.batches.pop_front()
            else {
                break;
            };
            paths.retain(|p| !removed.contains(&storage::path_key(p)));
            if paths.is_empty() {
                continue;
            }
            // Explicit choices update history as one ordered group. Restoring
            // a session or receiving watch events must not reorder history.
            for path in paths.iter().take(session::RECENT_LIMIT).rev() {
                self.remember_root(path);
            }
            let mut old = if replace {
                std::mem::take(&mut self.tree.roots)
            } else {
                Vec::new()
            };
            let mut first = None;
            let mut load = Vec::new();
            for path in paths {
                let key = storage::path_key(&path);
                if let Some(i) = self
                    .tree
                    .roots
                    .iter()
                    .position(|r| storage::path_key(&r.path) == key)
                {
                    if self.tree.roots[i]
                        .errors
                        .contains_key(&self.tree.roots[i].path)
                    {
                        load.push(i);
                    }
                    continue;
                }
                let saved = old
                    .iter()
                    .position(|r| storage::path_key(&r.path) == key)
                    .map(|i| old.swap_remove(i).saved())
                    .unwrap_or_else(|| FolderRoot {
                        path: path.clone(),
                        ..Default::default()
                    });
                let id = self.tree.next();
                let mut root = Root::new(id, saved);
                root.resolve(path);
                root.rebuild();
                let i = self.tree.roots.len();
                first.get_or_insert(i);
                if !root.collapsed {
                    load.push(i);
                }
                self.tree.roots.push(root);
            }
            self.tree.reveal = None;
            self.show_sidebar(cx);
            for i in load {
                let root = &self.tree.roots[i];
                self.list_dir(root.id, root.path.clone(), cx);
            }
            if let Some(i) = first {
                self.tree
                    .scroll
                    .scroll_to_item(self.tree.offset(i), ScrollStrategy::Top);
            }
            self.save_folders(cx);
            self.update_tree(cx);
        }
    }

    pub(crate) fn close_folder(&mut self, cx: &mut Cx) {
        self.tree.batches.clear();
        self.tree.roots.clear();
        self.tree.reveal = None;
        self.save_folders(cx);
        self.update_tree(cx);
    }

    pub(super) fn remove_root(&mut self, id: u64, cx: &mut Cx) {
        let Some(i) = self.tree.index(id) else {
            return;
        };
        let removed = self.tree.roots.remove(i);
        for batch in &mut self.tree.batches {
            batch.removed.insert(storage::path_key(&removed.path));
        }
        self.tree.reveal = None;
        self.save_folders(cx);
        self.update_tree(cx);
    }

    pub(super) fn reorder_root(&mut self, source: u64, target: u64, cx: &mut Cx) {
        if source == target || self.composing(cx) {
            return;
        }
        if let (Some(from), Some(to)) = (self.tree.index(source), self.tree.index(target)) {
            let root = self.tree.roots.remove(from);
            self.tree.roots.insert(to, root);
            self.tree
                .scroll
                .scroll_to_item(self.tree.offset(to), ScrollStrategy::Nearest);
            self.save_folders(cx);
            cx.notify();
        }
    }

    pub(super) fn collapse_roots(&mut self, cx: &mut Cx) {
        self.tree.reveal = None;
        for root in &mut self.tree.roots {
            root.collapsed = true;
            root.invalidate(&root.path.clone());
            root.rebuild();
        }
        self.save_folders(cx);
        self.update_tree(cx);
    }

    pub(crate) fn reveal_active(&mut self, cx: &mut Cx) {
        if self.composing(cx) || self.native_dialog {
            return;
        }
        let Some(tab) = self.tabs.get(self.layout.active) else {
            return;
        };
        let Some(path) = tab.doc.path.as_ref() else {
            return self.warn(
                self.tr("请先保存当前文档。", "Save this document first.")
                    .into(),
                cx,
            );
        };
        let Some(i) = self.tree.containing(path) else {
            return self.warn(
                self.tr(
                    "当前文件不在已打开的文件夹中。",
                    "This file is outside the open folders.",
                )
                .into(),
                cx,
            );
        };
        self.tree.reveal = Some(Reveal {
            root: self.tree.roots[i].id,
            path: path.clone(),
            tab: tab.id,
            retried: HashSet::new(),
        });
        self.show_sidebar(cx);
        self.schedule(cx);
        self.advance_reveal(cx);
        self.update_tree(cx);
    }

    // Follow only children that actually appeared in a parent listing.
    // Never infer directories from a filename or recurse into siblings.
    pub(super) fn advance_reveal(&mut self, cx: &mut Cx) {
        let Some(mut target) = self.tree.reveal.take() else {
            return;
        };
        if !self
            .tabs
            .get(self.layout.active)
            .is_some_and(|t| t.id == target.tab && t.doc.path.as_ref() == Some(&target.path))
        {
            return;
        }
        let Some(i) = self.tree.index(target.root) else {
            return;
        };
        if storage::path_key(&self.tree.roots[i].path) == storage::path_key(&target.path) {
            self.warn(
                self.tr("在文件树中找不到当前文件。", "File not found in the tree.")
                    .into(),
                cx,
            );
            return;
        }
        let root = &mut self.tree.roots[i];
        let mut parent = root.path.clone();
        let mut changed = root.collapsed;
        root.collapsed = false;
        let mut found = None;
        let mut load = None;
        let depth = parent.components().count();
        let descendants = target
            .path
            .ancestors()
            .take(target.path.components().count().saturating_sub(depth))
            .collect::<Vec<_>>();
        for child in descendants.into_iter().rev() {
            if root.requests.contains_key(&parent) {
                break;
            }
            let item = root.entries.get(&parent).and_then(|entries| {
                entries.iter().find(|e| e.path == child).or_else(|| {
                    #[cfg(windows)]
                    {
                        let key = storage::path_key(child);
                        entries.iter().find(|e| storage::path_key(&e.path) == key)
                    }
                    #[cfg(not(windows))]
                    None
                })
            });
            // An externally replaced file can now be a directory. Treat it
            // as a missing leaf, including the one bounded listing retry.
            let Some(entry) = item.filter(|e| !e.dir || child != target.path) else {
                // At most one fresh listing for a stale or missing ancestor.
                if target.retried.insert(parent.clone()) {
                    load = Some(parent);
                } else {
                    self.warn(
                        self.tr("在文件树中找不到当前文件。", "File not found in the tree.")
                            .into(),
                        cx,
                    );
                    return;
                }
                break;
            };
            if !entry.dir {
                if storage::path_key(&entry.path) == storage::path_key(&target.path) {
                    found = Some(entry.clone());
                } else {
                    self.warn(
                        self.tr("无法展开链接。", "Cannot expand a link.").into(),
                        cx,
                    );
                    return;
                }
                break;
            }
            parent.clone_from(&entry.path);
            changed |= root.open.insert(parent.clone());
        }
        if changed {
            root.rebuild();
            self.save_folders(cx);
        }
        if let Some(path) = load {
            self.list_dir(self.tree.roots[i].id, path, cx);
        }
        let Some(entry) = found else {
            if !self.tree.roots[i].requests.is_empty() {
                self.tree.reveal = Some(target);
            }
            return;
        };
        if let Some(row) = self.tree.roots[i]
            .rows
            .iter()
            .position(|row| matches!(row, Row::Item(e, _) if Arc::ptr_eq(e, &entry)))
        {
            let index = self.tree.offset(i) + usize::from(self.tree.roots.len() > 1) + row;
            self.tree
                .scroll
                .scroll_to_item(index, ScrollStrategy::Center);
            // A slower earlier root can still insert rows above the target.
            if self.tree.roots[..=i].iter().any(|r| !r.requests.is_empty()) {
                self.tree.reveal = Some(target);
            }
        }
    }
}
