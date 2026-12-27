use super::*;
use crate::storage::SaveDestination;
use rfd::{AsyncFileDialog, AsyncMessageDialog, MessageButtons, MessageDialogResult, MessageLevel};
use std::collections::VecDeque;

mod preflight;
use preflight::{Rejection, Reservation};

struct Loaded {
    doc: Document,
    text: String,
    dirty: bool,
    // Positions and view offsets are only meaningful for the saved body.
    pos: Option<(u32, u32)>,
    unavailable: Option<String>,
}

enum Restored {
    Ready(Loaded),
    Deferred(Document, (u32, u32)),
}

pub(super) fn exceeds_open_limit(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() > storage::OPEN_LIMIT)
}

// Pin the directory even when its final child is missing. Keep the original
// leaf: a later symlink at that name must not redirect an explicit reload.
fn resolved_parent(path: &Path) -> Option<PathBuf> {
    Some(
        storage::canonical(path.parent()?)
            .ok()?
            .join(path.file_name()?),
    )
}

impl Tab {
    pub(super) fn restore_view(&self, view: session::ViewState, cx: &mut Cx) {
        self.editor.update(cx, |s, cx| {
            if !view.selections.is_empty()
                && view.selections.len() <= 1024
                && view.selections.iter().all(|(r, _)| {
                    r.start <= r.end
                        && r.end <= s.text().len()
                        && s.text().is_char_boundary(r.start)
                        && s.text().is_char_boundary(r.end)
                })
            {
                s.set_selections(view.selections, cx);
            }
            let (x, y) = view.scroll;
            if x.is_finite() && y.is_finite() {
                s.set_scroll_offset(point(px(x.clamp(-1e8, 0.)), px(0.)), cx);
                s.set_scroll_y_f64(y.clamp(-1e9, 0.), cx);
            }
        });
    }
}

impl Loaded {
    fn check_pending(self, pending: Option<&Path>) -> Result<Self, String> {
        if let (Some(path), Some(pending)) = (self.doc.path.as_deref(), pending)
            && (storage::same_entry(path, pending) || storage::same_file(path, pending))
        {
            return Err("A save is in progress. Try again shortly.".into());
        }
        Ok(self)
    }

    fn from_disk(path: &Path) -> Result<Self, String> {
        let (doc, text) = storage::read(path).map_err(|e| format!("{} · {e}", path.display()))?;
        Ok(Self {
            doc,
            text,
            dirty: false,
            pos: None,
            unavailable: None,
        })
    }

    fn restore(tab: Saved<String>, store: &Store) -> Self {
        let mut pos = Some(tab.position);
        let (doc, text, dirty) = match (tab.draft, tab.doc.path.as_deref()) {
            (Some(text), path) => {
                let len = path
                    .and_then(|p| std::fs::metadata(p).ok())
                    .filter(|m| m.is_file())
                    .map_or(0, |m| m.len());
                (
                    Document {
                        large_on_disk: len >= LARGE as u64,
                        over_open_limit: len > storage::OPEN_LIMIT,
                        ..tab.doc
                    },
                    text,
                    true,
                )
            }
            (None, Some(path)) => {
                let loaded = if store.is_internal(path) {
                    Err("会话保留路径。Reserved session path.".into())
                } else {
                    storage::restore_clean(&tab.doc)
                };
                match loaded {
                    Ok((doc, text)) => {
                        if doc.fingerprint != tab.doc.fingerprint
                            || doc.encoding != tab.doc.encoding
                        {
                            pos = None;
                        }
                        (doc, text, false)
                    }
                    Err(error) => {
                        // Keep a missing clean tab as a retryable reference. Never
                        // give its empty placeholder a permit to overwrite disk.
                        return Self {
                            doc: Document {
                                fingerprint: None,
                                path: resolved_parent(path).or(tab.doc.path.clone()),
                                over_open_limit: exceeds_open_limit(path),
                                ..tab.doc
                            },
                            text: String::new(),
                            dirty: false,
                            pos: None,
                            unavailable: Some(error),
                        };
                    }
                }
            }
            (None, None) => (tab.doc, String::new(), false),
        };
        Self {
            doc,
            text,
            dirty,
            pos,
            unavailable: None,
        }
    }
}

// Keep the requested name even on read errors. An already open tab can
// still be focused and checked if its file was removed or grew past 10 MiB.
struct Opened {
    path: PathBuf,
    result: Result<Loaded, String>,
    // Only ordinary opens can fall back to the UTF-8 browser. An explicit
    // encoding request must never silently switch to a different decoder.
    read_only: bool,
}

impl Opened {
    fn new(path: PathBuf, result: Result<Loaded, String>) -> Self {
        // A failed read has no canonical document path. Resolve the parent
        // anyway: a recent entry may refer to a short name or directory alias
        // even after the child has disappeared.
        let path = if result.is_err() {
            storage::canonical(&path)
                .ok()
                .or_else(|| resolved_parent(&path))
                .unwrap_or(path)
        } else {
            path
        };
        Self {
            path,
            result,
            read_only: false,
        }
    }

    fn read(path: PathBuf, reserved: &[PathBuf]) -> Self {
        let result = Loaded::from_disk(&path).and_then(|t| {
            reserved
                .iter()
                .try_fold(t, |file, path| file.check_pending(Some(path)))
        });
        let mut opened = Self::new(path, result);
        opened.read_only = opened.result.is_err()
            && exceeds_open_limit(&opened.path)
            && !reserved.iter().any(|p| {
                storage::same_entry(p, &opened.path) || storage::same_file(p, &opened.path)
            });
        opened
    }

    fn batch(mut paths: Vec<PathBuf>, reserved: &[PathBuf]) -> Vec<Self> {
        // Only collapse consecutive copies. A,B,A must still open tabs in
        // that order of first appearance and leave A selected.
        paths.dedup();
        paths.into_iter().map(|p| Self::read(p, reserved)).collect()
    }
}

enum Batch {
    CloseOne(Option<usize>),
    Close(VecDeque<usize>),
    Save(VecDeque<(usize, SaveRevision)>),
}

#[derive(PartialEq)]
struct SaveRevision {
    revision: u64,
    discard_generation: u64,
}

impl Tab {
    fn save_revision(&self) -> SaveRevision {
        SaveRevision {
            revision: self.revision,
            discard_generation: self.discard_generation,
        }
    }
}

// Keep the failed destination separate from the tab's saved document.
// Retrying must never turn a failed Save As into a write to the source.
struct SaveAttempt {
    id: usize,
    revision: u64,
    destination: SaveDestination,
    close: bool,
    batch: Option<Batch>,
}

enum SaveChoice {
    SaveAs,
    Retry,
    KeepEditing,
}

impl Batch {
    // Save All authorizes only the revisions visible at invocation. Closing
    // asks separately before discarding or writing the current dirty revision.
    fn pop(&mut self) -> Option<(usize, Option<SaveRevision>)> {
        match self {
            Self::CloseOne(id) => id.take().map(|id| (id, None)),
            Self::Close(ids) => ids.pop_front().map(|id| (id, None)),
            Self::Save(revisions) => revisions.pop_front().map(|(id, rev)| (id, Some(rev))),
        }
    }
}

pub(super) struct Startup {
    active: usize,
    restored: Vec<Restored>,
    opened: Vec<Opened>,
}

impl Startup {
    // Start the same bounded, ordered read as soon as the session has been
    // accepted. Kit, fonts and the native window can initialise in parallel.
    pub(super) fn prepare(
        store: &Arc<Store>,
        tabs: Vec<Saved<String>>,
        requested_active: usize,
        paths: Vec<PathBuf>,
        executor: &BackgroundExecutor,
    ) -> Task<Self> {
        let store = store.clone();
        let active = if requested_active < tabs.len() {
            requested_active
        } else {
            0
        };
        executor.spawn(async move {
            let restored = tabs
                .into_iter()
                .enumerate()
                .map(|(i, tab)| {
                    if i != active && tab.draft.is_none() && tab.doc.path.is_some() {
                        Restored::Deferred(tab.doc, tab.position)
                    } else {
                        Restored::Ready(Loaded::restore(tab, &store))
                    }
                })
                .collect::<Vec<_>>();
            let opened = Opened::batch(paths, &[]);
            Self {
                active,
                restored,
                opened,
            }
        })
    }
}

impl Workspace {
    pub(super) fn startup(&mut self, work: Task<Startup>, w: &mut Window, cx: &mut Cx) {
        cx.spawn_in(w, async move |weak, cx| {
            let Startup {
                active,
                restored,
                opened,
            } = work.await;
            let _ = weak.update_in(cx, |this, w, cx| {
                let mut views = std::mem::take(&mut this.layout.views).into_iter();
                for (i, res) in restored.into_iter().enumerate() {
                    let view = views.next();
                    match res {
                        Restored::Deferred(doc, position) => {
                            this.append(doc, String::new(), false, Some((i, (0, 0))), w, cx);
                            if let Some(tab) = this.tabs.last_mut() {
                                tab.pending_restore = Some(DeferredView { position, view });
                                tab.baseline = None;
                                tab.count = None;
                            }
                        }
                        Restored::Ready(t) => {
                            let missing = t.unavailable;
                            this.append(
                                t.doc,
                                t.text,
                                t.dirty,
                                Some((i, t.pos.unwrap_or_default())),
                                w,
                                cx,
                            );
                            if let Some(tab) = this.tabs.last_mut() {
                                tab.prune_bookmarks(cx);
                                if t.pos.is_some()
                                    && let Some(view) = view
                                {
                                    tab.restore_view(view, cx);
                                }
                            }
                            if let Some(err) = missing {
                                this.watch.mark_unavailable(this.next_id);
                                this.warn(
                                    format!(
                                        "{} · {err}",
                                        this.tr(
                                            "文件暂不可用，已保留标签",
                                            "File unavailable, tab kept"
                                        )
                                    ),
                                    cx,
                                );
                            }
                        }
                    }
                }
                this.layout.scratch.clear();
                this.layout.tab_tools.clear();
                this.loading = false;
                if !this.tabs.is_empty() {
                    this.activate(active, w, cx);
                }
                this.accept_files(opened, None, w, cx);
                if this.tabs.is_empty() {
                    this.new_tab(w, cx);
                }
                this.restore_folders(cx);
                if !cfg!(test) {
                    this.start_watch(w, cx);
                }
                this.probe_tabs(watch::Probe::Deferred, w, cx);
                #[cfg(feature = "bench")]
                measure::start(this, w, cx);
            });
        })
        .detach();
    }

    pub(super) fn open_tab(&self, path: &Path) -> Option<usize> {
        self.tabs.iter().position(|t| {
            t.doc
                .path
                .as_ref()
                .is_some_and(|p| storage::same_entry(p, path))
        })
    }

    // A dialog, file operation or IME can intervene after the request.
    // Retain the request and revalidate it once the UI can accept it.
    pub(super) fn when_ui_ready(
        &self,
        w: &mut Window,
        cx: &mut Cx,
        retry: impl FnOnce(&mut Self, &mut Window, &mut Cx) + 'static,
    ) {
        cx.spawn_in(w, async move |weak, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                match weak.update(cx, |this, cx| {
                    this.native_dialog || this.file_action || this.composing(cx)
                }) {
                    Ok(true) => continue,
                    Ok(false) => break,
                    Err(_) => return,
                }
            }
            let _ = weak.update_in(cx, retry);
        })
        .detach();
    }

    fn accept_files(
        &mut self,
        batch: Vec<Opened>,
        opening: Option<watch::Opening>,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        let mut active = None;
        let mut recent = Vec::with_capacity(batch.len());
        let mut preview = None;
        let mut skipped = 0;
        for Opened {
            path,
            result,
            read_only,
        } in batch
        {
            match result.and_then(|t| t.check_pending(self.pending_save.as_deref())) {
                Ok(t) => {
                    if t.doc
                        .path
                        .as_ref()
                        .is_some_and(|p| self.store.is_internal(p))
                    {
                        self.warn(
                            self.tr(
                                "文件由会话管理器使用，无法打开。",
                                "This file is reserved for session recovery.",
                            )
                            .into(),
                            cx,
                        );
                        continue;
                    }
                    if let Some(path) = &t.doc.path {
                        recent.push(path.clone());
                    }
                    // Atomic saves replace one directory entry. A different
                    // hard link must keep its own name, even for identical bytes.
                    if let Some(path) = &t.doc.path
                        && let Some(i) = self.open_tab(path)
                    {
                        active = Some(i);
                        self.watch.reopen(self.tabs[i].id);
                        if !self.tabs[i].awaiting_restore() {
                            self.read_again(i, false, None, w, cx);
                        }
                        continue;
                    }
                    if self.tabs.len() == 1
                        && !self.tabs[0].tools.pinned
                        && self.tabs[0].doc.path.is_none()
                        && !self.tabs[0].dirty
                        && self.tabs[0].revision == 0
                        && !self.tabs[0].saving
                        && self.tabs[0].editor.read(cx).text().len() == 0
                        && !self.composing(cx)
                    {
                        self.tabs.clear();
                    }
                    // A watcher may already have consumed the last change
                    // before this tab existed. Match the resolved path, even
                    // when the request used a symlink or directory alias.
                    let recheck = opening.as_ref().is_some_and(|events| {
                        t.doc.path.as_deref().is_some_and(|p| events.matches(p))
                    });
                    let index = self.tabs.len();
                    active = Some(index);
                    self.append(t.doc, t.text, false, None, w, cx);
                    if recheck {
                        self.read_again(index, false, None, w, cx);
                    }
                }
                Err(_) if let Some(i) = self.open_tab(&path) => {
                    active = Some(i);
                    self.watch.reopen(self.tabs[i].id);
                    if !self.tabs[i].awaiting_restore() {
                        self.read_again(i, false, None, w, cx);
                    }
                }
                Err(_)
                    if read_only
                        && !self.pending_save.as_ref().is_some_and(|p| {
                            storage::same_entry(p, &path) || storage::same_file(p, &path)
                        }) =>
                {
                    if preview.is_none() {
                        preview = Some(path);
                    } else {
                        skipped += 1;
                    }
                }
                Err(e) => self.warn(format!("{} · {e}", self.tr("打开失败", "Open failed")), cx),
            }
        }
        if let Some(i) = active {
            self.remember_batch(recent, cx);
            self.activate(i, w, cx);
            self.sync_watch();
        }
        if let Some(path) = preview {
            if self.tabs.is_empty() {
                self.new_tab(w, cx);
            }
            self.open_read_only(path, false, w, cx);
            if skipped != 0 {
                self.warn(
                    format!(
                        "{} · {skipped} {}",
                        self.tr(
                            "一次只能只读预览一个大文件",
                            "Only one large file can be previewed at a time"
                        ),
                        self.tr("个文件未打开", "files skipped")
                    ),
                    cx,
                );
            }
        }
    }

    pub(super) fn open_recent(&mut self, path: PathBuf, w: &mut Window, cx: &mut Cx) {
        if self.loading || self.native_dialog || self.composing(cx) {
            return;
        }
        if let Some(index) = self.open_tab(&path) {
            self.watch.reopen(self.tabs[index].id);
            self.activate(index, w, cx);
            if !self.tabs[index].awaiting_restore() {
                self.read_again(index, false, None, w, cx);
            }
            return;
        }
        if self.file_action {
            return self.when_ui_ready(w, cx, move |s, w, cx| s.open_recent(path, w, cx));
        }
        let epoch = self.file_epoch;
        let opening = self.watch.begin_open();
        let pending = self.pending_save.clone();
        let requested = path.clone();
        let work = cx.background_spawn(async move { Opened::read(path, pending.as_slice()) });
        cx.spawn_in(w, async move |weak, cx| {
            let opened = work.await;
            let _ = weak.update_in(cx, |this, w, cx| {
                if epoch != this.file_epoch
                    || this.file_action
                    || this.native_dialog
                    || this.composing(cx)
                {
                    return this
                        .when_ui_ready(w, cx, move |s, w, cx| s.open_recent(requested, w, cx));
                }
                if opened.result.is_err()
                    && !opened.read_only
                    && this.open_tab(&opened.path).is_none()
                {
                    this.layout.recent.retain(|p| p != &requested);
                    menus::native(&this.layout, cx);
                    this.schedule(cx);
                }
                this.accept_files(vec![opened], Some(opening), w, cx);
            });
        })
        .detach();
    }

    pub(super) fn open(&mut self, paths: Vec<PathBuf>, w: &mut Window, cx: &mut Cx) {
        self.open_requested(paths, Vec::new(), w, cx);
    }

    // A mixed drop may have waited for directory classification. Keep the
    // original save reservation until the files reach the normal open path.
    pub(super) fn open_requested(
        &mut self,
        paths: Vec<PathBuf>,
        reserved: Vec<PathBuf>,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        self.open_batch(paths, reserved, None, w, cx);
    }

    // A slow F4 or Quick Open request must not take focus or consume the
    // next navigation's line and column. Normal opens are independent.
    pub(super) fn open_batch(
        &mut self,
        paths: Vec<PathBuf>,
        mut reserved: Vec<PathBuf>,
        navigation: Option<u64>,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        if paths.is_empty()
            || self.loading
            || navigation.is_some_and(|n| n != self.explore.location_request)
        {
            return;
        }
        // Different saves may span classification, reading and deferred
        // retries. Keep every distinct reservation until the batch settles.
        if let Some(path) = &self.pending_save
            && !reserved.contains(path)
        {
            reserved.push(path.clone());
        }
        if self.file_action {
            return self.when_ui_ready(w, cx, move |s, w, cx| {
                s.open_batch(paths, reserved, navigation, w, cx)
            });
        }
        let epoch = self.file_epoch;
        let opening = self.watch.begin_open();
        let work = cx.background_spawn(async move { (Opened::batch(paths, &reserved), reserved) });
        cx.spawn_in(w, async move |weak, cx| {
            let (batch, reserved) = work.await;
            let _ = weak.update_in(cx, |this, w, cx| {
                if navigation.is_some_and(|n| n != this.explore.location_request) {
                    return;
                }
                if epoch != this.file_epoch
                    || this.file_action
                    || this.native_dialog
                    || this.composing(cx)
                {
                    let paths = batch.into_iter().map(|entry| entry.path).collect();
                    return this.when_ui_ready(w, cx, move |s, w, cx| {
                        s.open_batch(paths, reserved, navigation, w, cx)
                    });
                }
                if navigation.is_some() && batch.iter().all(|entry| entry.result.is_err()) {
                    this.cancel_location_request();
                }
                this.accept_files(batch, Some(opening), w, cx);
            });
        })
        .detach();
    }

    pub(super) fn show_dialog<T: 'static>(
        &mut self,
        w: &mut Window,
        cx: &mut Cx,
        dialog: impl Future<Output = T> + 'static,
        finish: impl FnOnce(&mut Self, T, &mut Window, &mut Cx) + 'static,
    ) {
        self.await_dialog(w, cx, dialog, move |this, choice, interrupted, w, cx| {
            if interrupted {
                this.warn(this.ime_interrupted().into(), cx);
            } else {
                finish(this, choice, w, cx);
            }
        });
    }

    // Both close and reload can discard a draft. Even if IME or a new disk
    // check blocks the action, the queued save has lost its authorization.
    pub(super) fn await_discard(
        &mut self,
        index: usize,
        discard: MessageDialogResult,
        dialog: impl Future<Output = MessageDialogResult> + 'static,
        w: &mut Window,
        cx: &mut Cx,
        finish: impl FnOnce(&mut Self, usize, MessageDialogResult, &mut Window, &mut Cx) + 'static,
    ) {
        let tab = &self.tabs[index];
        let (id, rev) = (tab.id, tab.revision);
        self.await_dialog(w, cx, dialog, move |this, answer, interrupted, w, cx| {
            if interrupted {
                this.warn(this.ime_interrupted().into(), cx);
            }
            let Some(index) = this.dialog_tab(id, rev) else {
                return;
            };
            if answer == discard {
                this.tabs[index].discard_generation += 1;
            }
            if !interrupted {
                finish(this, index, answer, w, cx);
            }
        });
    }

    fn ime_interrupted(&self) -> &'static str {
        self.tr(
            "操作已停止。请确认或取消输入法候选后重试。",
            "Operation stopped. Finish or cancel text composition and try again.",
        )
    }

    // Synchronous native dialogs pump the Windows message loop while GPUI
    // still holds its mutable App borrow. Even a caret blink can then panic.
    fn await_dialog<T: 'static>(
        &mut self,
        w: &mut Window,
        cx: &mut Cx,
        dialog: impl Future<Output = T> + 'static,
        finish: impl FnOnce(&mut Self, T, bool, &mut Window, &mut Cx) + 'static,
    ) {
        if self.native_dialog || self.loading || self.composing(cx) {
            return;
        }
        self.native_dialog = true;
        cx.spawn_in(w, async move |weak, cx| {
            let choice = dialog.await;
            let _ = weak.update_in(cx, |this, w, cx| {
                this.native_dialog = false;
                let interrupted = this.composing(cx);
                finish(this, choice, interrupted, w, cx);
            });
        })
        .detach();
    }

    fn text_dialog(&self) -> AsyncFileDialog {
        AsyncFileDialog::new()
            .add_filter(
                self.tr("文本文件", "Text files"),
                &[
                    "txt", "md", "json", "js", "ts", "tsx", "jsx", "css", "html", "xml", "yaml",
                    "yml", "rs", "toml", "log", "sh", "bash", "zsh",
                ],
            )
            .add_filter(self.tr("所有文件", "All files"), &["*"])
    }

    pub(super) fn pick(&mut self, w: &mut Window, cx: &mut Cx) {
        let dialog = self
            .text_dialog()
            .set_parent(w)
            .set_title(self.tr("打开文件", "Open files"));
        self.show_dialog(
            w,
            cx,
            async move { dialog.pick_files().await },
            |this, files, w, cx| {
                if let Some(files) = files {
                    this.open(files.iter().map(|f| f.path().to_owned()).collect(), w, cx);
                }
            },
        );
    }

    pub(super) fn pick_as(&mut self, label: &str, w: &mut Window, cx: &mut Cx) {
        if self.loading {
            return;
        }
        let dialog = self.text_dialog().set_parent(w).set_title(format!(
            "{} · {label}",
            self.tr("按编码打开", "Open with encoding")
        ));
        let encoding = label.to_owned();
        self.show_dialog(
            w,
            cx,
            async move { dialog.pick_file().await },
            move |this, choice, w, cx| {
                if let Some(file) = choice {
                    this.open_as(file.path().to_owned(), encoding, w, cx);
                }
            },
        );
    }

    fn open_as(&mut self, path: PathBuf, encoding: String, w: &mut Window, cx: &mut Cx) {
        if self.file_action {
            return self.when_ui_ready(w, cx, move |s, w, cx| s.open_as(path, encoding, w, cx));
        }
        let epoch = self.file_epoch;
        let opening = self.watch.begin_open();
        let pending = self.pending_save.clone();
        let task = cx.background_spawn(async move {
            let result = storage::read_as(&path, Some(&encoding)).and_then(|(doc, text)| {
                Loaded {
                    doc,
                    text,
                    dirty: false,
                    pos: None,
                    unavailable: None,
                }
                .check_pending(pending.as_deref())
            });
            (Opened::new(path, result), encoding)
        });
        cx.spawn_in(w, async move |weak, cx| {
            let (entry, encoding) = task.await;
            let _ = weak.update_in(cx, |this, w, cx| {
                if epoch != this.file_epoch
                    || this.file_action
                    || this.native_dialog
                    || this.composing(cx)
                {
                    return this.when_ui_ready(w, cx, move |s, w, cx| {
                        s.open_as(entry.path, encoding, w, cx)
                    });
                }
                this.accept_files(vec![entry], Some(opening), w, cx);
            });
        })
        .detach();
    }

    pub(super) fn save(
        &mut self,
        index: usize,
        save_as: bool,
        close: bool,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        self.save_next(index, save_as, close, None, w, cx);
    }

    /// Invalidate comparisons against the old baseline if edits race a write.
    pub(super) fn complete_write(
        &mut self,
        index: usize,
        doc: Document,
        baseline: Rope,
        rev: u64,
        w: &mut Window,
        cx: &mut Cx,
    ) -> bool {
        let tab = &mut self.tabs[index];
        let id = tab.id;
        let renamed = tab.doc.path != doc.path;
        tab.baseline = Some(baseline);
        tab.doc = doc;
        let oversized = tab.doc.over_open_limit;
        tab.scratch = None;
        tab.dirty = tab.revision != rev;
        let state = tab.editor.read(cx);
        let lang = tab.tools.language(&tab.doc, None, state.text().len());
        let composing = state.is_composing();
        if !composing && state.language_name().as_ref() != lang {
            tab.editor
                .update(cx, |s, cx| desk::apply_language(s, lang, w, cx));
        }
        let settled = !tab.dirty && !composing;
        if tab.dirty {
            tab.revision += 1;
            self.count_words(id, w, cx);
        }
        if renamed {
            // A longer name (or a newly required parent hint on another
            // tab) can push the active tab's close button out of view.
            self.tab_scroll.scroll_to_item(self.layout.active);
            if let Some(nav) = &mut self.navigator {
                nav.refresh(&self.tabs);
            }
            if index == self.layout.active {
                self.refresh_preview(cx);
            }
        }
        if !settled || oversized {
            let mut notice = self.tabs[index].display_location();
            if !settled {
                notice.push_str(self.tr(
                    " · 已保存较早的版本，最新修改仍未保存。",
                    " · Saved an earlier version. The latest edits are still unsaved.",
                ));
            }
            if oversized {
                notice.push_str(self.tr(
                    " · 已写入的文件超过 10 MiB，关闭后可能无法用 Runepad 重新打开。",
                    " · The saved file exceeds 10 MiB and may not reopen in Runepad after closing.",
                ));
            }
            self.warn(notice, cx);
        }
        settled
    }

    fn warn_tab(&mut self, index: usize, message: &str, cx: &mut Cx) {
        self.warn(
            format!("{} · {message}", self.tabs[index].display_location()),
            cx,
        );
    }

    fn warn_reloading(&mut self, index: usize, cx: &mut Cx) {
        self.warn_tab(
            index,
            self.tr(
                "正在重新加载，操作已停止。请核对内容后重试。",
                "Operation stopped while reloading. Review the file and try again.",
            ),
            cx,
        );
    }

    fn save_next(
        &mut self,
        index: usize,
        save_as: bool,
        close: bool,
        batch: Option<Batch>,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        if self.native_dialog {
            return;
        }
        let Some(tab) = self.tabs.get(index) else {
            return;
        };
        if self.watch.reloading(tab.id) {
            return self.warn_reloading(index, cx);
        }
        // A queued write to an original path leaves the switcher's IME alone.
        let composing = if matches!(batch, Some(Batch::Save(_))) {
            self.tabs_composing(cx)
        } else {
            self.composing(cx)
        };
        if self.tabs.iter().any(|t| t.saving) || composing {
            return self.warn_tab(
                index,
                self.tr(
                    "请等待保存完成或确认输入法候选。",
                    "Please wait for the save or finish composition.",
                ),
                cx,
            );
        }
        if tab.placeholder() {
            // A clean, unavailable tab is a placeholder, not an empty file.
            return self.warn_tab(
                index,
                self.tr(
                    "文件尚未加载，请先从磁盘重新加载。",
                    "File unavailable. Reload it from disk first.",
                ),
                cx,
            );
        }
        if !tab.dirty && !save_as && tab.doc.path.is_some() && tab.doc.fingerprint.is_some() {
            // A clean save must not replace an unchanged file or its metadata.
            self.read_again(index, false, None, w, cx);
            return;
        }
        if let Some(path) = tab
            .doc
            .path
            .clone()
            .filter(|_| !save_as && tab.doc.fingerprint.is_some())
        {
            self.write_to(index, SaveDestination::Original(path), close, batch, w, cx);
        } else if self.composing(cx)
            && let Some(Batch::Save(mut revisions)) = batch
        {
            // A picker would steal focus. Keep this entry in the original
            // queue so run_batch checks its ID and revision again on resume.
            revisions.push_front((tab.id, tab.save_revision()));
            self.when_ui_ready(w, cx, move |s, w, cx| {
                s.run_batch(Batch::Save(revisions), w, cx);
            });
        } else {
            self.pick_save_path(index, None, close, batch, w, cx);
        }
    }

    fn pick_save_path(
        &mut self,
        index: usize,
        failed: Option<&Path>,
        close: bool,
        batch: Option<Batch>,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        let tab = &self.tabs[index];
        let (id, rev) = (tab.id, tab.revision);
        // Keep the requested filename, but don't force the picker back to
        // an inaccessible directory.
        let name = match failed.and_then(Path::file_name) {
            Some(name) => name.to_string_lossy().into_owned(),
            None if tab.doc.path.is_some() => tab.name(),
            None => format!("{}.txt", tab.name()),
        };
        let directory = tab
            .doc
            .path
            .as_deref()
            .filter(|_| failed.is_none())
            .and_then(Path::parent);
        let mut dialog = self
            .text_dialog()
            .set_parent(w)
            .set_title(self.tr("另存为", "Save As"))
            .set_file_name(&name);
        if let Some(parent) = directory {
            dialog = dialog.set_directory(parent);
        }
        // GPUI's in-memory platform can drive the picker without opening a
        // system dialog. The same callback handles both selection and cancel.
        let simulated = cfg!(test)
            .then(|| cx.prompt_for_new_path(directory.unwrap_or(Path::new("")), Some(&name)));
        self.show_dialog(
            w,
            cx,
            async move {
                match simulated {
                    Some(result) => result.await.ok()?.ok()?,
                    None => dialog.save_file().await.map(|file| file.path().to_owned()),
                }
            },
            move |this, choice, w, cx| {
                if let Some(path) = choice
                    && let Some(index) = this.dialog_tab(id, rev)
                {
                    this.write_to(index, SaveDestination::save_as(path), close, batch, w, cx);
                }
            },
        );
    }

    fn dialog_tab(&self, id: usize, revision: u64) -> Option<usize> {
        self.tabs
            .iter()
            .position(|t| t.id == id && t.revision == revision && !t.saving)
    }

    fn write_to(
        &mut self,
        index: usize,
        destination: SaveDestination,
        close: bool,
        batch: Option<Batch>,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        if self.native_dialog || self.pending_save.is_some() {
            return;
        }
        let tab = &self.tabs[index];
        if self.file_action {
            return self.warn(
                self.tr(
                    "请在文件操作完成后重试保存。",
                    "Retry saving when the file operation finishes.",
                )
                .into(),
                cx,
            );
        }
        // Retry and picker callbacks enter here directly. Only background
        // checks may be cancelled when reserving a write.
        if self.watch.reloading(tab.id) {
            return self.warn_reloading(index, cx);
        }
        let doc = tab.doc.clone();
        let mut attempt = SaveAttempt {
            id: tab.id,
            revision: tab.revision,
            destination,
            close,
            batch,
        };
        let reservation = match Reservation::new(&mut attempt.destination, &doc) {
            Ok(t) => t,
            Err(e) => return self.save_failed(attempt, e, w, cx),
        };
        // These are the paths present at invocation. New opens check
        // pending_save again in accept_files, including already-read batches.
        let other_paths: Vec<_> = self
            .tabs
            .iter()
            .filter(|t| t.id != tab.id)
            .filter_map(|t| t.doc.path.clone())
            .collect();
        let store = self.store.clone();
        let reserved = reservation.path().to_owned();
        let confirming = reservation.confirm();
        let approval = confirming.then(|| {
            AsyncMessageDialog::new()
                .set_parent(w)
                .set_title("Runepad")
                .set_description(format!(
                    "{}\n{}",
                    self.tr("确认替换现有文件？", "Replace the existing file?"),
                    reserved.display()
                ))
                .set_buttons(MessageButtons::YesNo)
        });
        let history = self.history.enabled(&reserved) && doc.path.as_ref() == Some(&reserved);
        let previous = history.then(|| tab.baseline.clone()).flatten();
        if confirming {
            self.native_dialog = true;
        }
        self.pending_save = Some(reserved.clone());
        let tab = &mut self.tabs[index];
        let (id, rev) = (tab.id, tab.revision);
        let text = tab.editor.read(cx).text().clone();
        let baseline = text.clone();
        tab.saving = true;
        self.watch.cancel_read(id);
        cx.notify();
        let inspect = cx.background_spawn(async move {
            let inspected = reservation.inspect(&doc, &store, &other_paths);
            (inspected, doc, store)
        });
        cx.spawn_in(w, async move |weak, cx| {
            let (inspected, doc, store) = inspect.await;
            // New input may change the revision while we save the captured
            // Rope. Only a confirmation requires the draft to remain unchanged.
            let Ok(true) = weak.update_in(cx, |this, w, cx| {
                if this.pending_save.as_ref() != Some(&reserved)
                    || !this.tabs.iter().any(|t| t.id == id && t.saving)
                {
                    return false;
                }
                !confirming || inspected.is_err() || this.check_confirmation(&attempt, w, cx)
            }) else {
                return;
            };
            let failed_before_prompt = confirming && inspected.is_err();
            let result = match inspected {
                Err(e) => Err(e),
                Ok(target) => {
                    // Ask after taking the fingerprint, then revalidate it
                    // after syncing the temporary file.
                    if let Some(dialog) = approval {
                        let answer = dialog.show().await;
                        let Ok(true) = weak.update_in(cx, |this, w, cx| {
                            this.approve_reservation(&attempt, answer, w, cx)
                        }) else {
                            return;
                        };
                    }
                    cx.background_spawn(async move {
                        let text = text.to_string();
                        let doc = storage::write_checked(&doc, target, &text, |path| {
                            store.is_internal(path)
                        })?;
                        let warning = if history && let Some(path) = doc.path.as_deref() {
                            local_history::capture(store.data_dir(), path, previous.as_ref(), &text).err()
                        } else { None };
                        Ok((doc, warning))
                    })
                    .await
                }
            };
            let _ = weak.update_in(cx, |this, w, cx| {
                if failed_before_prompt {
                    this.native_dialog = false;
                }
                let Some(index) = this.tabs.iter().position(|t| t.id == id && t.saving) else {
                    return;
                };
                this.pending_save = None;
                this.tabs[index].saving = false;
                cx.notify();
                let recheck = this.watch.take_recheck(id);
                if recheck && result.is_err() {
                    this.read_again(index, false, None, w, cx);
                }
                match result {
                    Err(reason) => {
                        let message = match reason {
                            Rejection::Storage(error) => {
                                return this.save_failed(attempt, error, w, cx);
                            }
                            Rejection::Reserved => this.tr(
                                "此路径由会话管理器使用，请另选保存位置。",
                                "This path is reserved for session recovery. Choose another location.",
                            ),
                            Rejection::Open => this.tr(
                                "目标文件已在其他标签中打开。",
                                "Destination is open in another tab.",
                            ),
                        };
                        let path = menus::display_path(attempt.destination.path());
                        this.warn(format!("{path} · {message}"), cx)
                    }
                    Ok((doc, history_error)) => {
                        let batch = attempt.batch;
                        // A write can start and finish entirely inside an
                        // unrelated batch read. Do not accept its stale bytes.
                        this.file_epoch += 1;
                        let close = close && !(matches!(batch, Some(Batch::Close(_))) && this.tabs[index].tools.pinned);
                        let path = doc.path.clone();
                        let mut settled = this.complete_write(index, doc, baseline, rev, w, cx);
                        this.watch.forget(id);
                        if let Some(path) = path {
                            this.remember(&path, cx);
                        }
                        if settled && batch.is_none() && !this.tabs[index].doc.over_open_limit {
                            this.notice = None;
                        }
                        if close && settled {
                            // The target may disappear between rename and the
                            // UI callback, before a watch event can reach us.
                            this.tabs[index].protect_missing(cx);
                            if this.tabs[index].dirty {
                                settled = false;
                                this.warn_tab(
                                    index,
                                    this.tr(
                                        "写入后文件已丢失或被截空。已保留草稿，请另存。",
                                        "The file disappeared or was truncated after saving. Draft kept. Save As elsewhere.",
                                    ),
                                    cx,
                                );
                            }
                        }
                        // Focus can change during the write. Never replay a
                        // close later, even if the save itself succeeded.
                        if close && let Some(reason) = this.close_blocked(cx) {
                            let mut message = reason.to_owned();
                            if (!settled || this.tabs[index].doc.over_open_limit)
                                && let Some(detail) = &this.notice
                            {
                                message.push(' ');
                                message.push_str(detail);
                            }
                            this.warn(message, cx);
                            settled = false;
                        }
                        if close && settled {
                            this.remove(index, w, cx);
                        } else {
                            this.sync_watch();
                            if recheck {
                                this.read_again(index, false, None, w, cx);
                            }
                            this.sync_title(w);
                            this.schedule(cx);
                            cx.notify();
                        }
                        if let Some(err) = history_error {
                            let detail = this.notice.take().unwrap_or_default();
                            let message = this.tr(
                                "文件已写入，但本地历史未完整记录",
                                "File saved, but history is incomplete",
                            );
                            this.warn(format!("{message} · {err} {detail}"), cx);
                        }
                        if let Some(batch) = batch
                            && settled
                        {
                            this.run_batch(batch, w, cx);
                        }
                    }
                }
            });
        })
        .detach();
    }

    fn save_failed(
        &mut self,
        attempt: SaveAttempt,
        error: storage::SaveError,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        let path = menus::display_path(attempt.destination.path());
        let reason = match error {
            storage::SaveError::PermissionDenied => self.tr(
                "文件为只读或你没有写入权限。",
                "The file is read-only or you don’t have permission to write here.",
            ),
            storage::SaveError::InUse => self.tr(
                "文件正被其他程序占用。",
                "Another program is using this file.",
            ),
            storage::SaveError::Failed(e) => {
                return self.warn(
                    format!("{path} · {} · {e}", self.tr("保存失败", "Save failed")),
                    cx,
                );
            }
        };
        let SaveAttempt {
            id,
            revision,
            destination,
            close,
            batch,
        } = attempt;
        let title = self.tr("无法保存文件", "Couldn’t save file");
        let hint = self.tr(
            "内容仍在编辑器中。可另存到其他位置，或等文件可写后重试。",
            "Your changes are still in the editor. Save elsewhere or retry when the file is writable.",
        );
        let notice = format!("{path} · {title} · {reason} {hint}");
        if self.native_dialog
            || self.loading
            || self.composing(cx)
            || self.dialog_tab(id, revision).is_none()
        {
            return self.warn(notice, cx);
        }
        let detail = format!("{path}\n\n{reason} {hint}");
        let answer = self.save_prompt(title, detail, w, cx);
        self.await_dialog(w, cx, answer, move |this, answer, interrupted, w, cx| {
            if interrupted {
                return this.warn(format!("{notice} {}", this.ime_interrupted()), cx);
            }
            let Some(index) = this.dialog_tab(id, revision) else {
                return;
            };
            match answer {
                Some(SaveChoice::SaveAs) => {
                    this.pick_save_path(index, Some(destination.path()), close, batch, w, cx)
                }
                // Re-select, inspect and ask again before replacing any
                // other file. The previous attempt grants no write access.
                Some(SaveChoice::Retry) => this.write_to(index, destination, close, batch, w, cx),
                Some(SaveChoice::KeepEditing) => this.activate(index, w, cx),
                None => this.warn(notice, cx),
            }
        });
    }

    fn save_prompt(
        &self,
        title: &str,
        detail: String,
        w: &mut Window,
        cx: &mut Cx,
    ) -> impl Future<Output = Option<SaveChoice>> + use<> {
        let save_as = self.tr("另存为", "Save As");
        let retry = self.tr("重试", "Retry");
        let keep = self.tr("继续编辑", "Keep Editing");
        // GPUI's Linux fallback is pointer-only. Use the same keyboard-
        // accessible system dialog as the other confirmations there.
        #[cfg(all(target_os = "linux", not(test)))]
        {
            let _ = cx;
            let dialog = AsyncMessageDialog::new()
                .set_parent(w)
                .set_title(title)
                .set_description(detail)
                .set_buttons(MessageButtons::YesNoCancelCustom(
                    save_as.into(),
                    retry.into(),
                    keep.into(),
                ));
            async move {
                match dialog.show().await {
                    MessageDialogResult::Custom(label) if label == save_as => {
                        Some(SaveChoice::SaveAs)
                    }
                    MessageDialogResult::Custom(label) if label == retry => Some(SaveChoice::Retry),
                    MessageDialogResult::Custom(label) if label == keep => {
                        Some(SaveChoice::KeepEditing)
                    }
                    _ => None,
                }
            }
        }
        #[cfg(any(not(target_os = "linux"), test))]
        {
            let answer = w.prompt(
                PromptLevel::Warning,
                title,
                Some(&detail),
                &[
                    PromptButton::ok(save_as),
                    PromptButton::new(retry),
                    PromptButton::cancel(keep),
                ],
                cx,
            );
            async move {
                match answer.await {
                    Ok(0) => Some(SaveChoice::SaveAs),
                    Ok(1) => Some(SaveChoice::Retry),
                    Ok(2) => Some(SaveChoice::KeepEditing),
                    _ => None,
                }
            }
        }
    }

    fn approve_reservation(
        &mut self,
        attempt: &SaveAttempt,
        consent: MessageDialogResult,
        w: &mut Window,
        cx: &mut Cx,
    ) -> bool {
        self.native_dialog = false;
        if consent != MessageDialogResult::Yes {
            self.release_reservation(attempt.id, w, cx);
            return false;
        }
        self.check_confirmation(attempt, w, cx)
    }

    // Recheck before displaying a prompt as well as after the answer. A slow
    // preflight can overlap a newly started IME composition.
    fn check_confirmation(&mut self, attempt: &SaveAttempt, w: &mut Window, cx: &mut Cx) -> bool {
        if self.reservation_current(attempt.id, attempt.revision, cx) {
            return true;
        }
        self.native_dialog = false;
        self.release_reservation(attempt.id, w, cx);
        let reason = if self.composing(cx) {
            self.ime_interrupted()
        } else {
            self.tr(
                "草稿已更改，请确认输入后重试保存。",
                "Draft changed. Finish editing and retry the save.",
            )
        };
        self.warn(
            format!(
                "{} · {reason}",
                menus::display_path(attempt.destination.path())
            ),
            cx,
        );
        false
    }

    fn reservation_current(&self, id: usize, revision: u64, cx: &App) -> bool {
        self.tabs
            .iter()
            .any(|t| t.id == id && t.saving && t.revision == revision)
            && !self.composing(cx)
    }

    fn release_reservation(&mut self, id: usize, w: &mut Window, cx: &mut Cx) {
        let Some(index) = self.tabs.iter().position(|t| t.id == id && t.saving) else {
            return;
        };
        self.pending_save = None;
        self.tabs[index].saving = false;
        if self.watch.take_recheck(id) {
            self.read_again(index, false, None, w, cx);
        }
        cx.notify();
    }

    pub(super) fn request_close(&mut self, index: usize, w: &mut Window, cx: &mut Cx) {
        if let Some(tab) = self.tabs.get(index) {
            self.close_one(tab.id, w, cx);
        }
    }

    pub(super) fn close_one(&mut self, id: usize, w: &mut Window, cx: &mut Cx) {
        self.run_batch(Batch::CloseOne(Some(id)), w, cx);
    }

    pub(super) fn close_many(&mut self, ids: Vec<usize>, w: &mut Window, cx: &mut Cx) {
        self.run_batch(Batch::Close(ids.into()), w, cx);
    }

    fn close_blocked(&self, cx: &App) -> Option<&'static str> {
        if self.composing(cx) {
            Some(self.tr(
                "已停止关闭标签。请确认或取消输入法候选后重试。",
                "Stopped closing tabs. Finish or cancel text composition and try again.",
            ))
        } else if self.native_dialog {
            Some(self.tr(
                "已停止关闭标签。请关闭对话框后重试。",
                "Stopped closing tabs. Close the dialog and try again.",
            ))
        } else {
            None
        }
    }

    pub(super) fn save_all(&mut self, w: &mut Window, cx: &mut Cx) {
        if self.native_dialog || self.navigator.is_some() {
            return;
        }
        // A later tab's reload may have failed by the time the queue reaches
        // it. Never authorize its old draft while the read is outstanding.
        if let Some(i) = self
            .tabs
            .iter()
            .position(|t| t.dirty && self.watch.reloading(t.id))
        {
            return self.warn_reloading(i, cx);
        }
        let revisions = self
            .tabs
            .iter()
            .filter(|t| t.dirty)
            .map(|t| (t.id, t.save_revision()))
            .collect();
        self.run_batch(Batch::Save(revisions), w, cx);
    }

    /// Resume by stable ID after a successful write. A failed/cancelled save,
    /// new input during close, or a cancelled close stops the whole batch.
    fn run_batch(&mut self, mut batch: Batch, w: &mut Window, cx: &mut Cx) {
        if self.native_dialog {
            // An unrelated picker can open during the write. Only resume
            // an already authorized Save All queue, never a close request.
            if matches!(&batch, Batch::Save(rest) if !rest.is_empty()) {
                self.when_ui_ready(w, cx, move |s, w, cx| s.run_batch(batch, w, cx));
            }
            return;
        }
        let close = !matches!(batch, Batch::Save(_));
        while let Some((id, revision)) = batch.pop() {
            let Some(index) = self.tabs.iter().position(|t| t.id == id) else {
                continue;
            };
            if matches!(batch, Batch::Close(_)) && self.tabs[index].tools.pinned {
                continue;
            }
            if close && !self.tabs[index].dirty {
                self.tabs[index].protect_missing(cx);
                if self.tabs[index].dirty {
                    // A cancelled prompt or ongoing composition can leave
                    // this newly protected copy open without another edit.
                    self.sync_title(w);
                    self.schedule(cx);
                    cx.notify();
                }
            }
            let tab = &self.tabs[index];
            if close && let Some(reason) = self.close_blocked(cx) {
                return self.warn(reason.into(), cx);
            }
            if tab.saving {
                return self.warn_tab(
                    index,
                    self.tr("请等待保存完成。", "Please wait for the save to finish."),
                    cx,
                );
            }
            if tab.dirty {
                if close {
                    if self.watch.reloading(id) {
                        return self.warn_reloading(index, cx);
                    }
                    let dialog = AsyncMessageDialog::new()
                        .set_parent(w)
                        .set_title("Runepad")
                        .set_level(MessageLevel::Warning)
                        .set_buttons(MessageButtons::YesNoCancel)
                        .set_description(format!(
                            "{}\n{}",
                            tab.display_location(),
                            self.tr(
                                "保存此文件的更改？选择“否”将放弃未保存内容。",
                                "Save changes? Choosing No discards unsaved edits."
                            )
                        ));
                    return self.await_discard(
                        index,
                        MessageDialogResult::No,
                        async move { dialog.show().await },
                        w,
                        cx,
                        move |this, index, answer, w, cx| match answer {
                            MessageDialogResult::Yes => {
                                this.save_next(index, false, true, Some(batch), w, cx)
                            }
                            MessageDialogResult::No => {
                                if !matches!(batch, Batch::Close(_))
                                    || !this.tabs[index].tools.pinned
                                {
                                    this.remove(index, w, cx);
                                }
                                this.run_batch(batch, w, cx);
                            }
                            _ => {}
                        },
                    );
                }
                if revision != Some(tab.save_revision()) {
                    return self.warn_tab(
                        index,
                        self.tr(
                            "草稿已更改或已选择放弃修改，全部保存已停止。请检查后重试。",
                            "The draft changed or you chose to discard it. Save All stopped. Review the file and try again.",
                        ),
                        cx,
                    );
                }
                return self.save_next(index, false, false, Some(batch), w, cx);
            }
            if close {
                self.remove(index, w, cx);
            }
        }
    }

    pub(super) fn convert_encoding(&mut self, label: &str, w: &mut Window, cx: &mut Cx) {
        if storage::ENCODINGS.contains(&label) {
            self.set_format(Some(label), None, w, cx);
        }
    }

    pub(super) fn set_eol(&mut self, label: &str, w: &mut Window, cx: &mut Cx) {
        if matches!(label, "LF" | "CRLF" | "CR") {
            self.set_format(None, Some(label), w, cx);
        }
    }

    fn set_format(
        &mut self,
        encoding: Option<&str>,
        eol: Option<&str>,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        let Some(tab) = self.tabs.get_mut(self.layout.active) else {
            return;
        };
        if tab.placeholder() {
            return self.warn(
                self.tr(
                    "文件未加载，无法转换格式。请先从磁盘重新加载。",
                    "File unavailable. Reload it before converting the format.",
                )
                .into(),
                cx,
            );
        }
        if tab.saving || tab.editor.read(cx).is_composing() {
            return self.warn(
                self.tr(
                    "请等待保存完成或确认输入法候选。",
                    "Please wait for the save or finish composition.",
                )
                .into(),
                cx,
            );
        }
        if let Some(label) = encoding
            && tab.doc.encoding != label
        {
            tab.doc.set_save_encoding(label);
        } else if let Some(label) = eol
            && tab.doc.eol != label
        {
            tab.doc.eol = label.into();
        } else {
            return;
        }
        tab.dirty = true;
        tab.revision += 1;
        tab.baseline = None;
        let id = tab.id;
        self.count_words(id, w, cx);
        self.sync_title(w);
        self.schedule(cx);
        self.warn(
            self.tr(
                "将在下次保存时转换格式。",
                "The new format will be applied when you save.",
            )
            .into(),
            cx,
        );
    }

    fn remove(&mut self, index: usize, w: &mut Window, cx: &mut Cx) {
        let removed = self.tabs.remove(index);
        if let Some(path) = removed.doc.path {
            self.closed_paths.retain(|p| !storage::same_entry(p, &path));
            self.closed_paths.push(path);
            if self.closed_paths.len() > 30 {
                self.closed_paths.remove(0);
            }
        }
        self.watch.forget(removed.id);
        self.sync_watch();
        if self.tabs.is_empty() {
            return self.new_tab(w, cx);
        }
        let next = self.layout.active - usize::from(index < self.layout.active);
        self.activate(next.min(self.tabs.len() - 1), w, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::Loaded;
    use crate::{
        session::{Saved, Store},
        storage,
    };

    #[test]
    fn closing_before_watch_events_still_detects_removed_and_truncated_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("closing.txt");
        std::fs::write(&path, "中文").unwrap();
        assert!(crate::has_disk_copy(&path, true));
        std::fs::write(&path, "").unwrap();
        assert!(!crate::has_disk_copy(&path, true));
        assert!(crate::has_disk_copy(&path, false));
        std::fs::remove_file(&path).unwrap();
        assert!(!crate::has_disk_copy(&path, false));
    }

    #[test]
    fn an_in_flight_save_reserves_the_destination_until_commit() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("target.txt");
        std::fs::write(&file, "before").unwrap();
        let target = storage::select(&storage::Document::default(), &file).unwrap();
        let loaded = Loaded::from_disk(&file).unwrap();
        assert!(loaded.check_pending(Some(&target.path)).is_err());
        let alias = dir.path().join("alias.txt");
        std::fs::hard_link(&file, &alias).unwrap();
        assert!(
            Loaded::from_disk(&alias)
                .unwrap()
                .check_pending(Some(&target.path))
                .is_err()
        );
        assert!(
            Loaded::from_disk(&file)
                .unwrap()
                .check_pending(None)
                .is_ok()
        );
        #[cfg(windows)]
        {
            // The name is still reserved if the file disappeared between
            // the worker read and accepting its result on the UI thread.
            let loaded = Loaded::from_disk(&file).unwrap();
            std::fs::remove_file(&file).unwrap();
            let pending = target.path.with_file_name("TARGET.txt");
            assert!(loaded.check_pending(Some(&pending)).is_err());
        }
    }

    #[test]
    fn missing_clean_tab_is_retryable_but_cannot_overwrite_a_later_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("work.txt");
        std::fs::write(&path, "original").unwrap();
        let (doc, _) = storage::read(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        let loaded = Loaded::restore(
            Saved {
                doc,
                draft: None,
                position: (4, 0),
            },
            &Store::open(dir.path()).unwrap(),
        );
        assert!(loaded.unavailable.is_some());
        std::fs::write(&path, "externally recreated").unwrap();
        assert!(storage::select(&loaded.doc, &path).is_err());
    }

    #[test]
    fn empty_dirty_tab_wins_over_disk_and_keeps_original_fingerprint() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("work.txt");
        std::fs::write(&file, "disk").unwrap();
        let (doc, _) = storage::read(&file).unwrap();
        std::fs::write(&file, "external").unwrap();
        let loaded = Loaded::restore(
            Saved {
                doc,
                draft: Some(String::new()),
                position: (0, 0),
            },
            &Store::open(dir.path()).unwrap(),
        );
        assert!(loaded.dirty && loaded.text.is_empty());
        let mut destination = storage::SaveDestination::Original(file.canonicalize().unwrap());
        let target = destination.select(&loaded.doc).unwrap().inspect().unwrap();
        assert!(storage::write(&loaded.doc, target, &loaded.text).is_err());
    }
}

#[cfg(all(test, feature = "ui-tests"))]
mod ui_tests;
