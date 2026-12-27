//! A read-only search overlay, independent of the per-tab find/replace state.
//! Queries, excerpts and decorations stay in memory and out of checkpoints.
mod engine;
mod export;
mod jump;
mod query;
mod recall;
#[cfg(test)]
mod tests;
mod view;

use super::*;
use component::{
    WindowExt,
    input::{
        self, InputState, RangeDecoration, RangeDecorationCollection, RangeDecorationStyle,
        TextareaState,
    },
};
use engine::{Batch, Buffer, Invalid, Mode, Options, Report, Request, Version};
use export::Export;
pub(crate) use query::{query_field, query_value, query_view};
use std::sync::atomic::{AtomicBool, Ordering};
use ui::Palette;

// Spaces around the separator are padding. A pasted tab is literal data,
// even when it is the entire keyword.
pub(crate) fn keyword_terms(raw: &str) -> impl Iterator<Item = &str> {
    raw.split('|')
        .map(|s| s.trim_matches(|ch: char| ch != '\t' && ch.is_whitespace()))
        .filter(|s| !s.is_empty())
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Scope {
    Folders,
    Open,
    Names,
    Lines,
}

enum FolderChoice {
    Current,
    All,
    Custom(PathBuf),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ResultRow {
    Folder(usize),
    File { first: usize, matches: usize },
    Hit(usize),
}

#[derive(Default)]
pub(super) struct Explore {
    panel: Option<Panel>,
    // The last nonempty cross-file search owns the original inputs and
    // scroll handle. A separate path chooser never replaces it.
    saved: Option<Box<Panel>>,
    jump: Option<jump::Jump>,
    pub(super) location_request: u64,
    marks: Option<(RangeDecorationCollection, Subscription)>,
}

struct Panel {
    focus: FocusHandle,
    query: Entity<TextareaState>,
    invalid_query: bool,
    filter: Entity<InputState>,
    _events: [Subscription; 3],
    scope: Scope,
    options: Options,
    choice: FolderChoice,
    roots: Vec<PathBuf>,
    default_folder: Option<PathBuf>,
    previous: Option<FocusHandle>,
    scroll: UniformListScrollHandle,
    selected: usize,
    job: Option<Task<()>>,
    cancelled: Arc<AtomicBool>,
    report: Report,
    export: Export,
    // Collapsing a group changes only the visible list. Copy and export
    // still use all matching lines, excluding headers and context.
    rows: Vec<ResultRow>,
    collapsed: std::collections::HashSet<usize>,
    folded_files: std::collections::HashSet<usize>,
    // Raw report row and occurrence inside the line, independent of headings.
    visited: Option<(usize, usize)>,
    note: Option<&'static str>,
    // When a source path is ambiguous the user must explicitly choose.
    location: Option<jump::Location>,
}

impl Panel {
    fn folder(&self) -> Option<&Path> {
        match &self.choice {
            FolderChoice::Current => self.default_folder.as_deref(),
            FolderChoice::Custom(path) => Some(path),
            FolderChoice::All => None,
        }
    }

    fn rebuild_rows(&mut self) {
        self.rows.clear();
        self.extend_rows(0, 0);
    }

    fn extend_rows(&mut self, start: usize, groups: usize) {
        if self.report.groups.is_empty() {
            self.add_files(start..self.report.rows.len());
        } else {
            // Only the last existing root can receive more rows.
            for i in groups.saturating_sub(1)..self.report.groups.len() {
                if i >= groups {
                    self.rows.push(ResultRow::Folder(i));
                }
                if !self.collapsed.contains(&i) {
                    let range = self.report.groups[i].rows.clone();
                    self.add_files(start.max(range.start)..range.end);
                }
            }
        }
    }

    // A continuing file can gain a header before its first hit, or update
    // an existing header's count. No other visible rows move on append.
    fn row_index(&self, index: usize, expected: ResultRow) -> Option<usize> {
        match (self.rows.get(index)?, expected) {
            (ResultRow::File { first, .. }, ResultRow::File { first: old, .. })
                if *first == old =>
            {
                Some(index)
            }
            (ResultRow::File { first, .. }, ResultRow::Hit(raw))
                if *first == raw && self.rows.get(index + 1) == Some(&expected) =>
            {
                Some(index + 1)
            }
            (row, _) if *row == expected => Some(index),
            _ => None,
        }
    }

    fn append(&mut self, batch: Batch) {
        let selected = self.rows.get(self.selected).copied();
        let mut start = self.report.rows.len();
        let groups = self.report.groups.len();
        self.report.append(batch);
        // A batch can start in the middle of a file, including with trailing
        // context alone. Regroup just that visible suffix and the new rows.
        // A collapsed root ends in a Folder, so it stays collapsed.
        if matches!(self.scope, Scope::Folders | Scope::Open)
            && let Some(next) = self.report.rows.get(start)
        {
            while let Some(&row) = self.rows.last() {
                let raw = match row {
                    ResultRow::Hit(i) | ResultRow::File { first: i, .. } => i,
                    ResultRow::Folder(_) => break,
                };
                if !Arc::ptr_eq(&next.source, &self.report.rows[raw].source) {
                    break;
                }
                self.rows.pop();
                start = raw;
            }
        }
        self.extend_rows(start, groups);
        if let Some(row) = selected {
            self.selected = self.row_index(self.selected, row).unwrap_or(self.selected);
        } else if !self.rows.is_empty() {
            self.selected = self.rows.iter().position(
                |row| matches!(row, ResultRow::Hit(i) if !self.report.rows[*i].spans.is_empty())
            ).unwrap_or(0);
            self.scroll
                .scroll_to_item(self.selected, ScrollStrategy::Nearest);
        }
    }

    fn current(&self, request: &Arc<AtomicBool>) -> bool {
        Arc::ptr_eq(&self.cancelled, request) && !request.load(Ordering::Relaxed)
    }

    fn complete(&self) -> bool {
        self.job.is_none() && !self.cancelled.load(Ordering::Relaxed)
    }

    fn clear_results(&mut self) {
        self.cancel();
        self.selected = 0;
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        self.report = Report::default();
        self.rows.clear();
        self.collapsed.clear();
        self.folded_files.clear();
        self.visited = None;
        self.note = None;
    }

    fn cancel(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
        self.job = None;
        self.export = Export::Inline;
    }
}

impl Drop for Panel {
    fn drop(&mut self) {
        self.cancel();
    }
}

impl Explore {
    pub(crate) fn next_location_request(&mut self) -> u64 {
        self.location_request += 1;
        self.jump = None;
        self.location_request
    }

    pub(super) fn visible(&self) -> bool {
        self.panel.is_some()
    }

    pub(super) fn composing(&self, cx: &App) -> bool {
        self.panel
            .as_ref()
            .is_some_and(|p| p.query.read(cx).is_composing() || p.filter.read(cx).is_composing())
    }

    pub(super) fn refocus(&mut self, w: &mut Window, cx: &mut Cx) {
        if let Some(panel) = &mut self.panel {
            panel.previous = None;
            panel.query.focus_handle(cx).focus(w, cx);
        }
    }

    fn clear_marks(&mut self, cx: &mut App) {
        if let Some((marks, _)) = self.marks.take() {
            marks.dispose(cx);
        }
    }
}

fn colors(p: Palette) -> [Hsla; 6] {
    [
        p.accent,
        p.folder,
        p.code,
        p.markup,
        rgb(0xcd4567).into(),
        rgb(0x389745).into(),
    ]
}

impl Workspace {
    fn can_explore(&self, w: &mut Window, cx: &mut Cx) -> bool {
        !self.loading
            && !self.tabs.is_empty()
            && !self.native_dialog
            && self.navigator.is_none()
            && !w.has_active_dialog(cx)
            && !self.composing(cx)
    }

    pub(super) fn show_explore(&mut self, mut scope: Scope, w: &mut Window, cx: &mut Cx) {
        if self.explore.visible() || !self.can_explore(w, cx) {
            return;
        }
        self.cancel_location_request();
        // Changing the active document alone must not redirect the search.
        let default_folder = self.default_search_folder();
        if scope == Scope::Folders && default_folder.is_none() {
            scope = Scope::Open;
        }
        self.title_menu = None;
        let active = self.tabs[self.layout.active].editor.read(cx);
        let seed = (scope != Scope::Names
            && !active.selected_range().is_empty()
            && active.selected_range().len() <= 400)
            .then(|| active.selected_text().to_string())
            .filter(|s| !s.contains(['\n', '\r']))
            .unwrap_or_default();
        let placeholder = self.tr(
            "输入文字、关键词或文件名",
            "Search text, keywords or file names",
        );
        let globs = self.tr(
            "文件筛选，如 *.rs,*.log,!build/",
            "Files, e.g. *.rs,*.log,!build/",
        );
        let query = query_field(seed.clone(), placeholder, w, cx);
        let mask = if matches!(scope, Scope::Folders | Scope::Names) {
            "!.git/,!node_modules/,!target/"
        } else {
            ""
        };
        let filter = cx.new(|cx| {
            InputState::new(w, cx)
                .default_value(mask)
                .placeholder(globs)
                .validate(|s, _| s.len() <= 1024)
        });
        let query_id = query.entity_id();
        let events = [
            cx.observe(&query, |s, _, cx| s.explore_input_changed(cx)),
            cx.observe(&filter, |s, _, cx| s.explore_input_changed(cx)),
            // A focused result action can disappear when the list changes.
            // The saved panel may still be alive behind another search.
            cx.on_focus_lost(w, move |s, w, cx| {
                if let Some(p) = &s.explore.panel
                    && p.query.entity_id() == query_id
                    && p.focus.is_rendered(w)
                    && s.can_explore(w, cx)
                {
                    p.query.focus_handle(cx).focus(w, cx);
                    w.defer(cx, |w, _| w.refresh());
                }
            }),
        ];
        let previous = w.focused(cx);
        query.update(cx, |s, cx| {
            s.focus_handle(cx).focus(w, cx);
            s.select_all(w, cx);
        });
        self.explore.panel = Some(Panel {
            focus: cx.focus_handle(),
            query,
            invalid_query: false,
            filter,
            _events: events,
            previous,
            scope,
            choice: FolderChoice::Current,
            roots: self.root_paths(),
            default_folder,
            options: Options {
                query: seed,
                globs: mask.to_owned(),
                ..Default::default()
            },
            scroll: UniformListScrollHandle::new(),
            selected: 0,
            job: None,
            cancelled: Arc::new(AtomicBool::new(false)),
            report: Report::default(),
            export: Export::Inline,
            rows: Vec::new(),
            collapsed: Default::default(),
            folded_files: Default::default(),
            visited: None,
            note: None,
            location: None,
        });
        self.run_explore(cx);
    }

    fn explore_input_changed(&mut self, cx: &mut Cx) {
        if self.explore.composing(cx) {
            return;
        }
        let Some(panel) = self.explore.panel.as_mut().filter(|p| p.location.is_none()) else {
            return;
        };
        let value = query_value(panel.query.read(cx), 4096);
        let invalid = value.is_none();
        let query = value.unwrap_or_default();
        let filter = panel.filter.read(cx).value();
        if invalid != panel.invalid_query
            || query.as_ref() != panel.options.query
            || filter.as_ref() != panel.options.globs
        {
            panel.invalid_query = invalid;
            panel.options.query = query.to_string();
            panel.options.globs = filter.to_string();
            self.run_explore(cx);
        }
    }

    fn default_search_folder(&self) -> Option<PathBuf> {
        self.tabs
            .get(self.layout.active)
            .and_then(|tab| tab.doc.path.as_deref())
            .and_then(|path| self.tree.root_for_file(path))
            .or_else(|| self.layout.root_paths().next())
            .map(Path::to_owned)
    }

    // A delayed drop or folder picker can commit after the overlay opens.
    // A mere expansion or collapse must not restart a running search.
    pub(crate) fn explore_roots_changed(&mut self, cx: &mut Cx) {
        if !self
            .explore
            .panel
            .iter()
            .chain(self.explore.saved.as_deref())
            .any(|panel| {
                panel.location.is_none()
                    && !panel
                        .roots
                        .iter()
                        .map(PathBuf::as_path)
                        .eq(self.layout.root_paths())
            })
        {
            return;
        }
        let roots = self.root_paths();
        let default_folder = self.default_search_folder();
        let changed = self.tr(
            "目录列表已更改，请刷新查找。",
            "Folders changed. Refresh the search.",
        );
        for panel in self
            .explore
            .panel
            .iter_mut()
            .chain(self.explore.saved.as_deref_mut())
        {
            if panel.location.is_some() || panel.roots == roots {
                continue;
            }
            let affected = match panel.choice {
                FolderChoice::Current => panel.default_folder != default_folder,
                FolderChoice::Custom(_) => false,
                FolderChoice::All => true,
            };
            panel.roots.clone_from(&roots);
            panel.default_folder.clone_from(&default_folder);
            if panel.roots.len() < 2 && matches!(panel.choice, FolderChoice::All) {
                panel.choice = FolderChoice::Current;
            }
            if affected && matches!(panel.scope, Scope::Folders | Scope::Names) {
                panel.clear_results();
                if !panel.options.query.is_empty() {
                    panel.note = Some(changed);
                }
            }
        }
        cx.notify();
    }

    fn run_explore(&mut self, cx: &mut Cx) {
        if self.composing(cx) {
            return;
        }
        let Some(panel) = self.explore.panel.as_mut() else {
            return;
        };
        panel.clear_results();
        cx.notify();
        let scope = panel.scope;
        let mut options = panel.options.clone();
        if options.query.is_empty() {
            return;
        }
        if scope == Scope::Names && options.mode == Mode::Literal {
            options.query = options.query.replace('\\', "/");
        }
        if scope == Scope::Lines {
            options.globs.clear();
        }
        let roots = if matches!(panel.choice, FolderChoice::All) {
            panel.roots.clone()
        } else {
            panel.folder().map(Path::to_owned).into_iter().collect()
        };
        if matches!(scope, Scope::Folders | Scope::Names) && roots.is_empty() {
            let note = self.tr("请先选择目录", "Choose a folder first");
            if let Some(panel) = &mut self.explore.panel {
                panel.note = Some(note);
            }
            return;
        }
        let buffers = self
            .tabs
            .iter()
            .enumerate()
            .filter(|(i, _)| {
                scope != Scope::Names && (scope != Scope::Lines || *i == self.layout.active)
            })
            .map(|(_, t)| Buffer {
                id: t.id,
                revision: t.revision,
                name: t.display_location(),
                doc: t.doc.clone(),
                body: (!t.placeholder()).then(|| t.editor.read(cx).text().clone()),
            })
            .collect();
        let cancelled = Arc::new(AtomicBool::new(false));
        let request = Request {
            scope,
            options,
            roots,
            buffers,
            store: self.store.clone(),
            cancelled: cancelled.clone(),
        };
        let delay = cx.background_executor().timer(Duration::from_millis(220));
        let Some(panel) = self.explore.panel.as_mut() else {
            return;
        };
        panel.cancelled = cancelled.clone();
        panel.job = Some(cx.spawn(async move |weak, cx| {
            delay.await;
            // Every progress message owns at least one unique row. The entire
            // queue shares the same row and byte limits as the final report.
            let (progress, batches) = async_channel::unbounded();
            let work = cx.background_spawn(async move {
                request.stream(move |batch| {
                    let _ = progress.try_send(batch);
                })
            });
            while let Ok(batch) = batches.recv().await {
                let accepted = weak.update(cx, |s, cx| {
                    let Some(p) = s.explore.panel.as_mut().filter(|p| p.current(&cancelled)) else {
                        return false;
                    };
                    p.append(batch);
                    while let Ok(next) = batches.try_recv() {
                        p.append(next);
                    }
                    cx.notify();
                    true
                });
                if !matches!(accepted, Ok(true)) {
                    return;
                }
            }
            let result = work.await;
            let _ = weak.update(cx, |s, cx| {
                let note = match &result {
                    Err(Invalid::Query) => Some(s.tr(
                        "正则表达式无效或过长",
                        "Invalid or oversized regular expression",
                    )),
                    Err(Invalid::Keywords) => {
                        Some(s.tr("请用 | 分隔 1–6 个关键词", "Separate 1–6 keywords with |"))
                    }
                    Err(Invalid::FileFilter) => {
                        Some(s.tr("文件筛选无效或过长", "Invalid or oversized file filter"))
                    }
                    Ok(_) => None,
                };
                if let Some(p) = s.explore.panel.as_mut().filter(|p| p.current(&cancelled)) {
                    p.note = note;
                    if let Ok(tail) = result {
                        p.append(tail);
                    }
                    p.job = None;
                    p.prepare_export(cx);
                    cx.notify();
                }
            });
        }));
    }

    fn dismiss_explore(&mut self, w: &mut Window, cx: &mut Cx) {
        if self.composing(cx) || self.native_dialog {
            return;
        }
        if let Some(panel) = self.explore.panel.as_mut() {
            let previous = panel.previous.take();
            self.explore.stash();
            if let Some(focus) = previous.filter(|f| f.is_rendered(w)) {
                focus.focus(w, cx);
            } else {
                self.focus_before_open(w, cx);
            }
            cx.notify();
        }
    }

    fn step_result(&mut self, next: bool, cx: &mut Cx) {
        if self.composing(cx) {
            return;
        }
        if let Some(p) = &mut self.explore.panel {
            let n = p.rows.len();
            if n > 0 {
                p.selected = (p.selected + if next { 1 } else { n - 1 }) % n;
                p.visited = None;
                p.scroll.scroll_to_item(p.selected, ScrollStrategy::Nearest);
                cx.notify();
            }
        }
    }

    fn choose_search_folder(&mut self, w: &mut Window, cx: &mut Cx) {
        if !self.can_explore(w, cx) {
            return;
        }
        let dialog = rfd::AsyncFileDialog::new()
            .set_parent(w)
            .set_title(self.tr("在此目录中查找", "Search in Folder"));
        self.show_dialog(
            w,
            cx,
            async move { dialog.pick_folder().await },
            |s, choice, w, cx| {
                if let Some(p) = &mut s.explore.panel {
                    p.query.focus_handle(cx).focus(w, cx);
                    if let Some(folder) = choice {
                        p.choice = FolderChoice::Custom(folder.path().to_owned());
                        s.run_explore(cx);
                    }
                }
            },
        );
    }

    fn collect_lines(&mut self, open: bool, w: &mut Window, cx: &mut Cx) {
        if !self.can_explore(w, cx) || self.prune_explore(cx) {
            cx.notify();
            return;
        }
        let copied = self.tr("已复制匹配行", "Matching lines copied");
        let Some(p) = &mut self.explore.panel else {
            return;
        };
        if !p.complete() || p.report.matches == 0 || p.scope == Scope::Names {
            return;
        }
        // A worker must never overwrite a newer clipboard item, redirect
        // input or open a tab. Only consume the prepared text on a click.
        let text = match &mut p.export {
            Export::Inline => p.report.extract(),
            Export::Preparing { .. } => return,
            Export::Ready(text) => std::mem::take(text),
        };
        if open {
            self.explore.stash();
            self.append(Document::default(), text, true, None, w, cx);
            self.activate(self.tabs.len() - 1, w, cx);
        } else {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            if matches!(p.export, Export::Ready(_)) {
                p.prepare_export(cx);
            }
            if !p.report.limited {
                p.note = Some(copied);
            }
            cx.notify();
        }
    }

    fn pin_highlights(&mut self, w: &mut Window, cx: &mut Cx) {
        if !self.can_explore(w, cx) {
            return;
        }
        let Some(p) = &self.explore.panel else { return };
        if !p.complete() || p.scope != Scope::Lines {
            return;
        }
        let Some(row) = p.report.rows.first() else {
            return;
        };
        let tab = &self.tabs[self.layout.active];
        if !row.source.matches_editor(tab) {
            return self.run_explore(cx);
        }
        let palette = colors(Palette::new(cx));
        let decorations = p
            .report
            .rows
            .iter()
            .flat_map(|r| {
                r.spans
                    .iter()
                    .filter(|(span, _)| !span.is_empty())
                    .map(|(span, kind)| {
                        RangeDecoration::new((r.start + span.start)..(r.start + span.end))
                            .with_style(RangeDecorationStyle::Fill)
                            .with_color(palette[*kind].opacity(0.32))
                    })
            })
            .take(engine::MAX_MARKS)
            .collect();
        self.explore.clear_marks(cx);
        let marks = tab.editor.update(cx, |s, cx| {
            s.create_range_decorations_collection(decorations, cx)
        });
        let change = cx.subscribe(&tab.editor, |s, _, _: &input::InputEditsEvent, cx| {
            s.explore.clear_marks(cx)
        });
        self.explore.marks = Some((marks, change));
        self.dismiss_explore(w, cx);
    }
}
