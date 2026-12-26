//! A picker-local file list. No resident index or startup traversal.
use super::*;
use std::{
    cmp::Reverse,
    collections::{BinaryHeap, HashSet},
    fs,
    sync::atomic::{AtomicBool, Ordering},
};

const LIMIT: usize = 100_000;
const RESULTS: usize = 250;
const NAME_BUDGET: usize = 12 * 1024 * 1024;

#[derive(Default)]
pub(super) struct Quick {
    roots: Vec<PathBuf>,
    files: Option<Arc<Files>>,
    listing: Option<Task<()>>,
    stop_walk: Arc<AtomicBool>,
    stop_query: Arc<AtomicBool>,
    task: Option<Task<()>>,
    pub rows: Vec<Choice>,
    pub limited: bool,
    pub pending: bool,
}

type Files = (Vec<PathBuf>, bool);

impl Drop for Quick {
    fn drop(&mut self) {
        self.stop_walk.store(true, Ordering::Relaxed);
        self.stop_query.store(true, Ordering::Relaxed);
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Target {
    Path(PathBuf, bool),
    Position(usize, u64, usize, usize),
    Tool(&'static str, usize, u64),
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Choice {
    pub label: String,
    pub detail: String,
    pub target: Target,
}

pub(super) fn split_at_line(query: &str) -> (&str, Option<(usize, usize)>) {
    let s = query.trim();
    let Some((prefix, n)) = s.rsplit_once(':') else {
        return (s, None);
    };
    let Some(last) = n.parse::<usize>().ok().filter(|&n| n > 0) else {
        return (s, None);
    };
    if let Some((path, line)) = prefix.rsplit_once(':')
        && let Some(line) = line.parse::<usize>().ok().filter(|&n| n > 0)
    {
        return (path.trim(), Some((line, last)));
    }
    (prefix.trim(), Some((last, 1)))
}

pub(super) fn open_tabs(tabs: &[Tab], query: &str) -> Vec<usize> {
    if query.trim().starts_with(['>', '@']) {
        return vec![];
    }
    let (name, line) = split_at_line(query);
    if name.is_empty() && line.is_some() {
        return vec![];
    }
    filter_tabs(tabs, name)
}

fn walk(stop: &AtomicBool, roots: &[PathBuf]) -> Files {
    let mut files = vec![];
    let mut seen = HashSet::new();
    let mut pending: Vec<_> = roots.iter().rev().map(|r| (r.clone(), true)).collect();
    let mut remaining = LIMIT;
    let mut bytes = NAME_BUDGET;
    let mut skipped = false;
    while let Some((dir, explicit)) = pending.pop() {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        let Ok(path) = storage::canonical(&dir) else {
            skipped = true;
            continue;
        };
        if (!explicit && dir != path) || !seen.insert(storage::path_key(&path)) {
            continue;
        }
        let Ok(list) = fs::read_dir(path) else {
            skipped = true;
            continue;
        };
        for entry in list {
            if remaining == 0 || stop.load(Ordering::Relaxed) {
                return (files, true);
            }
            remaining -= 1;
            let Ok(entry) = entry else {
                skipped = true;
                continue;
            };
            let Ok(kind) = entry.file_type() else {
                skipped = true;
                continue;
            };
            if kind.is_symlink() {
                continue;
            }
            let child = entry.path();
            if kind.is_dir() {
                if matches!(
                    child.file_name().and_then(|v| v.to_str()),
                    Some(".git" | "node_modules" | "target")
                ) {
                    continue;
                }
                #[cfg(windows)]
                {
                    use std::os::windows::fs::MetadataExt;
                    if !entry
                        .metadata()
                        .is_ok_and(|m| m.file_attributes() & 0x400 == 0)
                    {
                        continue;
                    }
                }
            }
            let Some(left) = bytes.checked_sub(child.as_os_str().len()) else {
                return (files, true);
            };
            bytes = left;
            if kind.is_dir() {
                pending.push((child, false));
            } else if kind.is_file() {
                files.push(child);
            }
        }
    }
    (files, skipped)
}

fn paths(
    stop: &AtomicBool,
    listing: &Files,
    recent: &[PathBuf],
    mut used: HashSet<String>,
    query: &str,
    store: &Store,
) -> (Vec<Choice>, bool) {
    let (files, mut limited) = (&listing.0, listing.1);
    let mut matches = vec![];
    for (list, was_recent) in [(files.as_slice(), false), (recent, true)] {
        for path in list {
            if stop.load(Ordering::Relaxed) {
                return (vec![], false);
            }
            let Some(name) = path.file_name() else {
                continue;
            };
            if let Some(score) = rank(&name.to_string_lossy(), Some(path), query) {
                matches.push(Reverse((score, was_recent, path)));
            }
        }
    }
    // Heapify once, then take only enough entries to fill the bounded list.
    // A broad query may match all 100k paths.
    let mut matches = BinaryHeap::from(matches);
    let mut rows = Vec::new();
    while let Some(Reverse((_, recent, path))) = matches.pop() {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        if !used.insert(storage::path_key(path)) {
            continue;
        }
        if rows.len() == RESULTS {
            limited = true;
            break;
        }
        if store.is_internal(path) {
            continue;
        }
        rows.push(Choice {
            label: path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            detail: display_path(path),
            target: Target::Path(path.clone(), recent),
        });
    }
    (rows, limited)
}

fn outline(
    rope: Rope,
    id: usize,
    revision: u64,
    query: &str,
    stop: &AtomicBool,
) -> (Vec<Choice>, bool) {
    use component::input::RopeExt;
    let mut items = vec![];
    let query = query.trim().to_lowercase();
    for row in 0..rope.lines_len().min(LIMIT) {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        let start = rope.line_start_offset(row);
        let end = rope.floor_char_boundary(rope.line_end_offset(row).min(start + 512));
        let text = rope.slice(start..end).to_string();
        let line = text.trim();
        let header = line.starts_with('#') && line.trim_start_matches('#').starts_with(' ');
        let key = line.starts_with('"') && line.contains("\":");
        let signature = [
            "fn ",
            "function ",
            "def ",
            "class ",
            "struct ",
            "impl ",
            "enum ",
            "interface ",
            "func ",
            "type ",
        ]
        .iter()
        .any(|prefix| {
            line.trim_start_matches("pub ")
                .trim_start_matches("export ")
                .trim_start_matches("async ")
                .starts_with(prefix)
        });
        if (header || key || signature) && line.to_lowercase().contains(&query) {
            if items.len() == RESULTS {
                return (items, true);
            }
            items.push(Choice {
                label: line.to_owned(),
                detail: format!(":{}", row + 1),
                target: Target::Position(id, revision, row + 1, 1),
            });
        }
    }
    (items, rope.lines_len() > LIMIT)
}

const EXTRAS: &[(&str, &str)] = &[
    ("跨文件查找", "Find in Files"),
    ("返回搜索结果", "Return to Search Results"),
    ("与磁盘版本比较", "Compare with Disk"),
    ("预览 Markdown", "Preview Markdown"),
    ("实时追踪日志", "Follow Log"),
    ("新建同语言文档", "New with Same Language"),
    ("定位当前文件", "Reveal Current File"),
    ("切换空白与换行显示", "Toggle Whitespace"),
    ("切换专注模式", "Toggle Focus Mode"),
    ("设置", "Preferences"),
];

impl Workspace {
    pub(crate) fn new_same_language(&mut self, w: &mut Window, cx: &mut Cx) {
        if self.composing(cx) || self.loading {
            return;
        }
        let Some(tab) = self.tabs.get(self.layout.active) else {
            return;
        };
        let lang = tab.syntax();
        self.new_tab(w, cx);
        if lang != "text" {
            self.change_language(self.tabs[self.layout.active].id, Some(lang), w, cx);
        }
    }

    pub(crate) fn quick_roots_changed(&mut self, cx: &mut Cx) {
        if let Some(nav) = self.navigator.as_mut()
            && (nav.quick.listing.is_some() || nav.quick.files.is_some())
            && !nav
                .quick
                .roots
                .iter()
                .map(PathBuf::as_path)
                .eq(self.layout.root_paths())
        {
            nav.quick.stop_walk.store(true, Ordering::Relaxed);
            nav.quick.stop_walk = Arc::default();
            nav.quick.listing = None;
            nav.quick.files = None;
            let q = nav.committed.trim();
            if !q.starts_with(['>', '@']) && !split_at_line(q).0.is_empty() {
                if nav.selected >= nav.results.len() {
                    nav.selected = 0;
                    nav.scroll.scroll_to_item(0, ScrollStrategy::Nearest);
                }
                self.query_quick(cx);
            }
        }
    }

    pub(super) fn query_quick(&mut self, cx: &mut Cx) {
        let Some(nav) = self.navigator.as_mut() else {
            return;
        };
        let active = &self.tabs[self.layout.active];
        let (id, revision) = (active.id, active.revision);
        let q = nav.committed.trim();
        let quick = &mut nav.quick;
        quick.rows.clear();
        quick.limited = false;
        quick.pending = false;
        quick.stop_query.store(true, Ordering::Relaxed);
        quick.stop_query = Arc::default();
        quick.task = None;
        if q.is_empty() {
            return;
        }
        if let Some(cmd) = q.strip_prefix('>') {
            let cmd = cmd.trim().to_lowercase();
            for (zh, en) in transform::tool_labels().chain(EXTRAS.iter().copied()) {
                if zh.to_lowercase().contains(&cmd) || en.to_lowercase().contains(&cmd) {
                    let (label, hint) = if self.layout.locale == "en-US" {
                        (en, zh)
                    } else {
                        (zh, en)
                    };
                    quick.rows.push(Choice {
                        label: label.into(),
                        detail: hint.into(),
                        target: Target::Tool(en, id, revision),
                    });
                }
            }
            return;
        }
        let (name, line) = split_at_line(q);
        if name.is_empty()
            && let Some((row, col)) = line
        {
            quick.rows.push(Choice {
                label: format!("{}:{row}:{col}", active.name()),
                detail: String::new(),
                target: Target::Position(id, revision, row, col),
            });
            return;
        }
        let outline = q.strip_prefix('@').map(|filter| {
            (
                active.editor.read(cx).text().clone(),
                id,
                revision,
                filter.to_owned(),
            )
        });
        let stop = quick.stop_query.clone();
        quick.pending = true;
        quick.task = Some(cx.spawn(async move |weak, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(130))
                .await;
            let _ = weak.update(cx, |s, cx| {
                if let Some(nav) = s.navigator.as_mut()
                    && Arc::ptr_eq(&nav.quick.stop_query, &stop)
                {
                    nav.quick.task = None;
                    s.run_quick(outline, cx);
                }
            });
        }));
    }

    // Exactly one walk per set of roots. While a slow directory is being
    // enumerated, new queries replace the pending filter instead of blocking
    // a background thread each on the same traversal.
    fn run_quick(&mut self, outline_snapshot: Option<(Rope, usize, u64, String)>, cx: &mut Cx) {
        let Some(nav) = self.navigator.as_mut() else {
            return;
        };
        let quick = &mut nav.quick;
        let q = nav.committed.trim();
        let stop = quick.stop_query.clone();
        let job = if let Some((rope, id, revision, query)) = outline_snapshot {
            cx.background_spawn(async move { outline(rope, id, revision, &query, &stop) })
        } else if let Some(files) = quick.files.clone() {
            let name = split_at_line(q).0.replace('\\', "/").to_lowercase();
            let recent = self.layout.recent.clone();
            let used = self
                .tabs
                .iter()
                .filter_map(|t| t.doc.path.as_deref().map(storage::path_key))
                .collect();
            let store = self.store.clone();
            cx.background_spawn(async move { paths(&stop, &files, &recent, used, &name, &store) })
        } else {
            if quick.listing.is_none() {
                quick.roots = self.layout.root_paths().map(PathBuf::from).collect();
                let roots = quick.roots.clone();
                let stop = quick.stop_walk.clone();
                let cancel = stop.clone();
                let job = cx.background_spawn(async move { walk(&cancel, &roots) });
                quick.listing = Some(cx.spawn(async move |weak, cx| {
                    let files = job.await;
                    let _ = weak.update(cx, |s, cx| {
                        let Some(nav) = s
                            .navigator
                            .as_mut()
                            .filter(|n| Arc::ptr_eq(&n.quick.stop_walk, &stop))
                        else {
                            return;
                        };
                        nav.quick.files = Some(Arc::new(files));
                        nav.quick.listing = None;
                        // A new query could still be debouncing or running
                        // an outline search independently of this walk.
                        if nav.quick.pending && nav.quick.task.is_none() {
                            s.run_quick(None, cx);
                        }
                    });
                }));
            }
            return;
        };
        let stop = quick.stop_query.clone();
        quick.task = Some(cx.spawn(async move |weak, cx| {
            let result = job.await;
            let _ = weak.update(cx, |s, cx| {
                // The token belongs to one committed query in one picker.
                // Preedit does not cancel it: the IME may revert to the same
                // text and will then emit no new committed query.
                let Some(nav) = s
                    .navigator
                    .as_mut()
                    .filter(|n| Arc::ptr_eq(&n.quick.stop_query, &stop))
                else {
                    return;
                };
                nav.quick.pending = false;
                nav.quick.rows = result.0;
                nav.remove_open_paths(&s.tabs);
                nav.quick.limited = result.1;
                nav.quick.task = None;
                cx.notify();
            });
        }));
    }

    pub(super) fn choose_extra(&mut self, target: Target, w: &mut Window, cx: &mut Cx) {
        if self.composing(cx)
            || self.loading
            || self.native_dialog
            || w.has_active_dialog(cx)
            || self
                .navigator
                .as_ref()
                .is_none_or(|n| !n.quick.rows.iter().any(|item| item.target == target))
        {
            return;
        }
        let Some(nav) = self.navigator.take() else {
            return;
        };
        self.focus_before_open(w, cx);
        cx.notify();
        let tab = &self.tabs[self.layout.active];
        match target {
            Target::Path(path, _) => {
                self.open_quick_path(path, split_at_line(&nav.committed).1, w, cx)
            }
            Target::Position(id, rev, row, col)
                if (tab.id, tab.revision) == (id, rev) && !tab.placeholder() =>
            {
                go(tab, row, col, w, cx);
            }
            Target::Tool(en, id, rev) if (tab.id, tab.revision) == (id, rev) => match en {
                "Find in Files" => self.show_explore(explore::Scope::Folders, w, cx),
                "Return to Search Results" => self.recall_explore(w, cx),
                "Compare with Disk" => self.show_preview(previewer::Kind::Disk, w, cx),
                "Preview Markdown" => self.show_preview(previewer::Kind::Markdown, w, cx),
                "Follow Log" => self.show_preview(previewer::Kind::Tail, w, cx),
                "New with Same Language" => self.new_same_language(w, cx),
                "Reveal Current File" => self.reveal_active(cx),
                "Toggle Whitespace" => self.toggle_whitespace(w, cx),
                "Toggle Focus Mode" => self.toggle_focus_mode(w, cx),
                "Preferences" => self.settings_dialog(w, cx),
                _ => self.invoke_tool(en, w, cx),
            },
            _ => self.warn(
                self.tr(
                    "文档已更改，请重新打开。",
                    "Document changed. Open the picker again.",
                )
                .into(),
                cx,
            ),
        }
    }
}

pub(super) fn go(tab: &Tab, row: usize, col: usize, w: &mut Window, cx: &mut Cx) {
    use component::input::RopeExt;
    tab.editor.update(cx, |s, cx| {
        let rope = s.text();
        let row = row
            .saturating_sub(1)
            .min(rope.lines_len().saturating_sub(1));
        let start = rope.offset_to_offset_utf16(rope.line_start_offset(row));
        let end = rope.offset_to_offset_utf16(rope.line_end_offset(row));
        let at = rope.offset_utf16_to_offset(start.saturating_add(col.saturating_sub(1)).min(end));
        s.unfold_at(rope.offset_to_position(at), cx);
        s.set_selected_range(at..at, cx);
        s.focus_handle(cx).focus(w, cx);
    });
}

#[cfg(test)]
mod tests;
