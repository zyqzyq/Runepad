//! Directory state is owned by its root. The same path can be listed in an
//! ancestor and as a root without sharing expansion, errors or read tokens.
use super::*;
use session::FolderRoot;
use std::{
    collections::{BTreeSet, HashMap, HashSet, VecDeque},
    fs,
};

mod folders;
#[cfg(all(test, feature = "ui-tests"))]
mod ui_tests;
mod view;

struct Entry {
    path: PathBuf,
    name: String,
    dir: bool,
}

enum Row {
    Item(Arc<Entry>, usize),
    Status(PathBuf, usize),
}

struct Root {
    id: u64,
    path: PathBuf,
    collapsed: bool,
    resolved: bool,
    open: BTreeSet<PathBuf>,
    entries: HashMap<PathBuf, Vec<Arc<Entry>>>,
    requests: HashMap<PathBuf, u64>,
    recheck: HashSet<PathBuf>,
    errors: HashMap<PathBuf, String>,
    rows: Vec<Row>,
    visible: Vec<PathBuf>,
}

struct Reveal {
    root: u64,
    tab: usize,
    path: PathBuf,
    retried: HashSet<PathBuf>,
}

#[derive(Default)]
pub(super) struct Tree {
    roots: Vec<Root>,
    serial: u64,
    batches: VecDeque<folders::Batch>,
    reveal: Option<Reveal>,
    scroll: UniformListScrollHandle,
    menu: Option<EntityId>,
}

// A Unicode link name can still resolve to a non-Unicode directory. Never
// let such a target make the entire session (including drafts) unwritable.
fn canonical_folder(path: &Path, invalid: &str) -> Result<PathBuf, String> {
    let path = storage::canonical(path)?;
    if path.to_str().is_none() {
        return Err(invalid.to_owned());
    }
    Ok(path)
}

fn read(dir: &Path) -> Result<Vec<Arc<Entry>>, String> {
    let mut entries = vec![];
    for e in fs::read_dir(dir).map_err(|e| e.to_string())? {
        let e = e.map_err(|e| e.to_string())?;
        let Ok(kind) = e.file_type() else { continue };
        if !kind.is_file() && !kind.is_dir() && !kind.is_symlink() {
            continue;
        }
        entries.push(Arc::new(Entry {
            path: e.path(),
            name: e.file_name().to_string_lossy().into_owned(),
            // Do not auto-expand links outside a root or follow cycles.
            dir: kind.is_dir() && !kind.is_symlink(),
        }));
    }
    entries.sort_by_cached_key(|e| (!e.dir, e.name.to_lowercase()));
    Ok(entries)
}

impl Root {
    fn new(id: u64, saved: FolderRoot) -> Self {
        Self {
            id,
            path: saved.path,
            collapsed: saved.collapsed,
            resolved: false,
            open: saved.expanded.into_iter().collect(),
            entries: HashMap::new(),
            requests: HashMap::new(),
            recheck: HashSet::new(),
            errors: HashMap::new(),
            rows: Vec::new(),
            visible: Vec::new(),
        }
    }

    fn saved(&self) -> FolderRoot {
        FolderRoot {
            path: self.path.clone(),
            expanded: self.open.iter().cloned().collect(),
            collapsed: self.collapsed,
        }
    }

    // A restored path may still have its pre-canonical prefix. Stored paths
    // are hints only. Reads always descend through actual listed children.
    fn resolve(&mut self, resolved: PathBuf) {
        self.open = self
            .open
            .iter()
            .filter_map(|p| {
                let relative = p
                    .strip_prefix(&self.path)
                    .ok()
                    .or_else(|| p.strip_prefix(&resolved).ok())?;
                if relative.as_os_str().is_empty()
                    || !relative
                        .components()
                        .all(|c| matches!(c, std::path::Component::Normal(_)))
                {
                    return None;
                }
                Some(resolved.join(relative))
            })
            .collect();
        self.errors.remove(&self.path);
        self.path = resolved;
        self.resolved = true;
    }

    fn expanded(&self, path: &Path) -> bool {
        !self.collapsed && (path == self.path || self.open.contains(path))
    }

    fn contains_dir(&self, path: &Path) -> bool {
        path == self.path
            || path
                .parent()
                .and_then(|p| self.entries.get(p))
                .is_some_and(|items| items.iter().any(|e| e.dir && e.path == path))
    }

    // Retain expansion through renames, but never keep stale reads or data
    // for an invisible subtree. A collapsed branch is read again on demand.
    fn invalidate(&mut self, path: &Path) {
        self.entries.retain(|p, _| !p.starts_with(path));
        self.requests.retain(|p, _| !p.starts_with(path));
        self.recheck.retain(|p| !p.starts_with(path));
        self.errors.retain(|p, _| !p.starts_with(path));
    }

    fn accept(&mut self, path: PathBuf, items: Vec<Arc<Entry>>) -> Vec<PathBuf> {
        self.errors.remove(&path);
        if let Some(previous) = self.entries.get(&path) {
            let current: HashSet<_> = items.iter().filter(|e| e.dir).map(|e| &e.path).collect();
            let removed = previous
                .iter()
                .filter(|e| e.dir && !current.contains(&e.path))
                .map(|e| e.path.clone())
                .collect::<Vec<_>>();
            for missing in removed {
                self.invalidate(&missing);
            }
        }
        let children = items
            .iter()
            .filter(|e| {
                e.dir
                    && self.open.contains(&e.path)
                    && !self.entries.contains_key(&e.path)
                    && !self.requests.contains_key(&e.path)
                    && !self.errors.contains_key(&e.path)
            })
            .map(|e| e.path.clone())
            .collect();
        self.entries.insert(path, items);
        children
    }

    // Rebuild just this root. Rows share their entry with the listings, and
    // the uniform list only builds elements for the visible viewport.
    fn rebuild(&mut self) {
        self.rows.clear();
        self.visible.clear();
        if self.collapsed {
            return;
        }
        let mut stack = vec![(&self.path, 0, 0)];
        while let Some((parent, i, depth)) = stack.pop() {
            let listing = self.entries.get(parent);
            if i == 0 {
                if listing.is_some() {
                    self.visible.push(parent.clone());
                }
                if listing.is_none_or(Vec::is_empty) {
                    self.rows.push(Row::Status(parent.clone(), depth));
                }
            }
            if let Some(entry) = listing.and_then(|v| v.get(i)) {
                self.rows.push(Row::Item(entry.clone(), depth));
                stack.push((parent, i + 1, depth));
                if entry.dir && self.open.contains(&entry.path) {
                    stack.push((&entry.path, 0, depth + 1));
                }
            }
        }
    }
}

impl Tree {
    pub(super) fn adding_folders(&self) -> bool {
        !self.batches.is_empty()
    }

    fn next(&mut self) -> u64 {
        self.serial += 1;
        self.serial
    }

    fn index(&self, id: u64) -> Option<usize> {
        self.roots.iter().position(|r| r.id == id)
    }

    fn offset(&self, index: usize) -> usize {
        self.roots[..index]
            .iter()
            .map(|r| r.rows.len() + usize::from(self.roots.len() > 1))
            .sum()
    }

    pub(super) fn visible_dirs(&self) -> impl Iterator<Item = PathBuf> + '_ {
        self.roots.iter().flat_map(|r| r.visible.iter().cloned())
    }

    pub(super) fn unavailable_dirs(&self) -> impl Iterator<Item = PathBuf> + '_ {
        self.roots.iter().flat_map(|r| r.errors.keys().cloned())
    }
}

impl Workspace {
    fn invalid_folder_name(&self) -> &'static str {
        self.tr(
            "文件夹路径包含无效的 Unicode 字符。",
            "The folder path contains invalid Unicode.",
        )
    }

    fn save_folders(&mut self, cx: &mut Cx) {
        self.layout
            .set_folder_roots(self.tree.roots.iter().map(Root::saved).collect());
        self.explore_roots_changed(cx);
        self.quick_roots_changed(cx);
        self.schedule(cx);
    }

    fn update_tree(&mut self, cx: &mut Cx) {
        self.sync_watch();
        cx.notify();
    }

    pub(super) fn restore_folders(&mut self, cx: &mut Cx) {
        // Install every slot before starting independent background reads.
        // Checkpoints taken during restoration still have the entire layout.
        for saved in self.layout.folder_roots() {
            let id = self.tree.next();
            let mut root = Root::new(id, saved);
            root.rebuild();
            self.tree.roots.push(root);
        }
        for i in 0..self.tree.roots.len() {
            let root = &self.tree.roots[i];
            if !root.collapsed {
                self.list_dir(root.id, root.path.clone(), cx);
            }
        }
    }

    pub(super) fn refresh_visible(&mut self, path: &Path, cx: &mut Cx) {
        for i in 0..self.tree.roots.len() {
            let root = &mut self.tree.roots[i];
            if root.requests.contains_key(path) {
                // A tree operation may finish while an initial read is still
                // in flight, before any listing or watcher exists.
                root.recheck.insert(path.to_owned());
            } else if root.entries.contains_key(path) || root.errors.contains_key(path) {
                let id = root.id;
                self.list_dir(id, path.to_owned(), cx);
            }
        }
    }

    // Only our own successful rename proves the identity of the moved
    // branch. Keep each root's expansion hints, even for collapsed roots.
    pub(super) fn rename_branch(&mut self, before: &Path, after: &Path, cx: &mut Cx) {
        let mut changed = false;
        for root in &mut self.tree.roots {
            if !root.open.iter().any(|p| p.starts_with(before)) {
                continue;
            }
            root.invalidate(before);
            root.open = std::mem::take(&mut root.open)
                .into_iter()
                .map(|p| match p.strip_prefix(before) {
                    Ok(tail) if tail.as_os_str().is_empty() => after.to_owned(),
                    Ok(tail) => after.join(tail),
                    Err(_) => p,
                })
                .collect();
            root.rebuild();
            changed = true;
        }
        if changed {
            self.save_folders(cx);
            self.update_tree(cx);
        }
    }

    fn list_dir(&mut self, id: u64, path: PathBuf, cx: &mut Cx) {
        let Some(index) = self.tree.index(id) else {
            return;
        };
        let token = self.tree.next();
        let root = &mut self.tree.roots[index];
        if !root.expanded(&path) {
            return;
        }
        let may_resolve = root.path == path && !root.resolved;
        root.requests.insert(path.clone(), token);
        let invalid = self.invalid_folder_name();
        let redirected = self.tr("文件夹指向的位置已更改。", "The folder target has changed.");
        let task = cx.background_spawn(async move {
            let result = canonical_folder(&path, invalid).and_then(|resolved| {
                if !may_resolve && resolved != path {
                    return Err(redirected.into());
                }
                let entries = read(&resolved)?;
                Ok((resolved, entries))
            });
            (path, result)
        });
        cx.spawn(async move |weak, cx| {
            let (path, result) = task.await;
            let _ = weak.update(cx, |this, cx| {
                this.finish_listing(id, path, token, result, cx);
            });
        })
        .detach();
    }

    fn finish_listing(
        &mut self,
        id: u64,
        path: PathBuf,
        token: u64,
        result: Result<(PathBuf, Vec<Arc<Entry>>), String>,
        cx: &mut Cx,
    ) {
        let Some(index) = self.tree.index(id) else {
            return;
        };
        let root = &mut self.tree.roots[index];
        if root.requests.get(&path) != Some(&token) {
            return;
        }
        root.requests.remove(&path);
        let recheck = root.recheck.remove(&path);
        let retry = recheck.then(|| path.clone());
        match result {
            Ok((resolved, items)) => {
                if path == root.path && !root.resolved {
                    let before = root.saved();
                    root.resolve(resolved.clone());
                    let changed = root.saved() != before;
                    // Canonical aliases may be discovered in either order.
                    // The first slot always wins, even if it loaded last.
                    let key = storage::path_key(&resolved);
                    let mut seen = false;
                    let count = self.tree.roots.len();
                    self.tree.roots.retain(|r| {
                        if storage::path_key(&r.path) != key {
                            return true;
                        }
                        !std::mem::replace(&mut seen, true)
                    });
                    if changed || count != self.tree.roots.len() {
                        self.save_folders(cx);
                    }
                }
                let Some(index) = self.tree.index(id) else {
                    self.advance_reveal(cx);
                    return self.update_tree(cx);
                };
                let root = &mut self.tree.roots[index];
                let children = root.accept(resolved, items);
                root.rebuild();
                for child in children {
                    self.list_dir(id, child, cx);
                }
            }
            Err(error) => {
                let first = !root.errors.contains_key(&path);
                root.invalidate(&path);
                root.errors.insert(path.clone(), error.clone());
                root.rebuild();
                if first && self.notice.is_none() {
                    self.warn(format!("{} · {error}", menus::display_path(&path)), cx);
                }
            }
        }
        if let Some(path) = retry {
            self.list_dir(id, path, cx);
        }
        self.advance_reveal(cx);
        self.update_tree(cx);
    }

    fn toggle_dir(&mut self, id: u64, path: PathBuf, cx: &mut Cx) {
        let Some(i) = self.tree.index(id) else { return };
        if path.to_str().is_none() {
            return self.warn(self.invalid_folder_name().into(), cx);
        }
        let root = &mut self.tree.roots[i];
        if !root.contains_dir(&path) {
            return;
        }
        self.tree.reveal = None;
        if root.path == path {
            root.collapsed = !root.collapsed;
        } else if !root.open.remove(&path) {
            root.open.insert(path.clone());
        }
        let expand = root.expanded(&path);
        if !expand {
            root.invalidate(&path);
        }
        root.rebuild();
        if expand {
            self.list_dir(id, path, cx);
        }
        self.save_folders(cx);
        self.update_tree(cx);
    }

    fn refresh_dir(&mut self, id: u64, path: PathBuf, cx: &mut Cx) {
        let Some(i) = self.tree.index(id) else { return };
        let root = &self.tree.roots[i];
        if !root.contains_dir(&path) {
            return;
        }
        if !root.expanded(&path) {
            return self.toggle_dir(id, path, cx);
        }
        // Keep the old listings and their watches until replacements arrive.
        // A parent that stops listing a child also invalidates its token.
        let mut paths = root
            .visible
            .iter()
            .chain(root.errors.keys())
            .filter(|p| p.starts_with(&path) && **p != path)
            .cloned()
            .collect::<Vec<_>>();
        paths.push(path);
        for path in paths {
            self.list_dir(id, path, cx);
        }
    }
}

#[cfg(test)]
mod tests;
