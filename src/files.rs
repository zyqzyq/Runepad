use super::*;
use rfd::{FileDialog, MessageButtons, MessageDialog, MessageDialogResult, MessageLevel};

struct Loaded {
    doc: Document,
    text: String,
    dirty: bool,
    pos: (u32, u32),
    unavailable: Option<String>,
}

impl Loaded {
    fn check_pending(self, pending: Option<&Path>) -> Result<Self, String> {
        if pending.is_some() && self.doc.path.as_deref() == pending {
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
            pos: (0, 0),
            unavailable: None,
        })
    }

    fn restore(tab: Saved<String>) -> Result<Self, String> {
        let (doc, text, dirty) = match (tab.draft, tab.doc.path.as_deref()) {
            (Some(text), _) => (tab.doc, text, true),
            (None, Some(path)) => {
                match storage::read_as(path, Some(&tab.doc.encoding))
                    .or_else(|_| storage::read(path))
                {
                    Ok((doc, text)) => (doc, text, false),
                    Err(error) => {
                        // Keep a missing clean tab as a retryable reference. Never
                        // give its empty placeholder a permit to overwrite disk.
                        return Ok(Self {
                            doc: Document {
                                fingerprint: None,
                                ..tab.doc
                            },
                            text: String::new(),
                            dirty: false,
                            pos: tab.position,
                            unavailable: Some(error),
                        });
                    }
                }
            }
            (None, None) => (tab.doc, String::new(), false),
        };
        Ok(Self {
            doc,
            text,
            dirty,
            pos: tab.position,
            unavailable: None,
        })
    }
}

struct Batch {
    ids: std::collections::VecDeque<usize>,
    close: bool,
}

impl Workspace {
    pub(super) fn startup(
        &mut self,
        tabs: Vec<Saved<String>>,
        paths: Vec<PathBuf>,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        let work = cx.background_spawn(async move {
            let restored = tabs.into_iter().map(Loaded::restore).collect::<Vec<_>>();
            let opened = paths
                .into_iter()
                .map(|p| Loaded::from_disk(&p))
                .collect::<Vec<_>>();
            (restored, opened)
        });
        cx.spawn_in(w, async move |weak, cx| {
            let (restored, opened) = work.await;
            let _ = weak.update_in(cx, |this, w, cx| {
                let views = std::mem::take(&mut this.layout.views);
                let mut active = 0;
                for (i, res) in restored.into_iter().enumerate() {
                    match res {
                        Ok(t) => {
                            if i == this.layout.active {
                                active = this.tabs.len();
                            }
                            let missing = t.unavailable;
                            this.append(t.doc, t.text, t.dirty, t.pos, w, cx);
                            if let Some(view) = views.get(i)
                                && missing.is_none()
                                && let Some(tab) = this.tabs.last()
                            {
                                tab.editor.update(cx, |s, cx| {
                                    if view.selections.len() <= 1024
                                        && view.selections.iter().all(|(r, _)| {
                                            r.start <= r.end && r.end <= s.text().len()
                                        })
                                    {
                                        s.set_selections(view.selections.clone(), cx);
                                    }
                                    let (x, y) = view.scroll;
                                    if x.is_finite() && y.is_finite() {
                                        s.set_scroll_offset(
                                            point(px(x.clamp(-1e8, 0.)), px(0.)),
                                            cx,
                                        );
                                        s.set_scroll_y_f64(y.clamp(-1e9, 0.), cx);
                                    }
                                });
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
                        Err(e) => this.warn(
                            format!("{} · {e}", this.tr("无法恢复文件", "Cannot restore file")),
                            cx,
                        ),
                    }
                }
                this.loading = false;
                if !this.tabs.is_empty() {
                    this.activate(active, w, cx);
                }
                this.accept_files(opened, w, cx);
                if this.tabs.is_empty() {
                    this.new_tab(w, cx);
                }
                if let Some(path) = this.layout.root.clone() {
                    this.load_dir(path, true, cx);
                }
                if !cfg!(test) {
                    this.start_watch(w, cx);
                }
                for index in 0..this.tabs.len() {
                    if this.tabs[index].dirty {
                        this.read_again(index, false, None, w, cx);
                    }
                }
                #[cfg(feature = "bench")]
                measure::start(this, w, cx);
            });
        })
        .detach();
    }

    fn accept_files(&mut self, batch: Vec<Result<Loaded, String>>, w: &mut Window, cx: &mut Cx) {
        let mut active = None;
        for res in batch {
            match res.and_then(|t| t.check_pending(self.pending_save.as_deref())) {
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
                        self.remember(path);
                    }
                    if let Some(i) = self.tabs.iter().position(|tab| tab.doc.path == t.doc.path) {
                        active = Some(i);
                        continue;
                    }
                    if self.tabs.len() == 1
                        && self.tabs[0].doc.path.is_none()
                        && !self.tabs[0].dirty
                        && self.tabs[0].revision == 0
                        && !self.tabs[0].saving
                        && self.tabs[0].editor.read(cx).text().len() == 0
                        && !self.composing(cx)
                    {
                        self.tabs.clear();
                    }
                    active = Some(self.tabs.len());
                    self.append(t.doc, t.text, false, t.pos, w, cx);
                }
                Err(e) => self.warn(format!("{} · {e}", self.tr("打开失败", "Open failed")), cx),
            }
        }
        if let Some(i) = active {
            self.activate(i, w, cx);
            self.sync_watch();
        }
    }

    pub(super) fn open(&mut self, paths: Vec<PathBuf>, w: &mut Window, cx: &mut Cx) {
        if paths.is_empty() || self.loading {
            return;
        }
        // Also check the reservation as of the request. A save-and-close
        // could otherwise finish before an old read reaches accept_files.
        let pending = self.pending_save.clone();
        let work = cx.background_spawn(async move {
            paths
                .into_iter()
                .map(|p| Loaded::from_disk(&p)?.check_pending(pending.as_deref()))
                .collect::<Vec<_>>()
        });
        cx.spawn_in(w, async move |weak, cx| {
            let batch = work.await;
            let _ = weak.update_in(cx, |this, w, cx| this.accept_files(batch, w, cx));
        })
        .detach();
    }

    pub(super) fn pick(&mut self, w: &mut Window, cx: &mut Cx) {
        if let Some(paths) = FileDialog::new()
            .set_parent(w)
            .set_title(self.tr("打开文件", "Open files"))
            .pick_files()
        {
            self.open(paths, w, cx);
        }
    }

    pub(super) fn pick_as(&mut self, label: &str, w: &mut Window, cx: &mut Cx) {
        if self.loading {
            return;
        }
        let Some(path) = FileDialog::new()
            .set_parent(w)
            .set_title(format!(
                "{} · {label}",
                self.tr("按编码打开", "Open with encoding")
            ))
            .pick_file()
        else {
            return;
        };
        let encoding = label.to_owned();
        let pending = self.pending_save.clone();
        let task = cx.background_spawn(async move {
            let (doc, text) = storage::read_as(&path, Some(&encoding))?;
            Loaded {
                doc,
                text,
                dirty: false,
                pos: (0, 0),
                unavailable: None,
            }
            .check_pending(pending.as_deref())
        });
        cx.spawn_in(w, async move |weak, cx| {
            let entry = task.await;
            let _ = weak.update_in(cx, |this, w, cx| this.accept_files(vec![entry], w, cx));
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

    fn save_next(
        &mut self,
        index: usize,
        save_as: bool,
        close: bool,
        batch: Option<Batch>,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        let Some(tab) = self.tabs.get(index) else {
            return;
        };
        if self.tabs.iter().any(|t| t.saving) || self.composing(cx) {
            self.warn(
                self.tr(
                    "请等待保存完成或确认输入法候选。",
                    "Please wait for the save or finish composition.",
                )
                .into(),
                cx,
            );
            return;
        }
        if !tab.dirty && !save_as && tab.doc.path.is_some() && tab.doc.fingerprint.is_some() {
            // A clean save must not replace an unchanged file or its metadata.
            self.read_again(index, false, None, w, cx);
            return;
        }
        let doc = tab.doc.clone();
        let path = if let Some(path) = doc.path.clone().filter(|_| !save_as) {
            path
        } else {
            let name = if doc.path.is_some() {
                tab.name()
            } else {
                format!("{}.txt", tab.name())
            };
            let Some(path) = FileDialog::new()
                .set_parent(w)
                .set_title(self.tr("另存为", "Save As"))
                .set_file_name(name)
                .save_file()
            else {
                return;
            };
            path
        };
        let target = match storage::select(&doc, &path) {
            Ok(t) => t,
            Err(e) => return self.warn(e, cx),
        };
        if self.store.is_internal(&target.path) {
            return self.warn(
                self.tr(
                    "此路径由会话管理器使用，请另选保存位置。",
                    "This path is reserved for session recovery. Choose another location.",
                )
                .into(),
                cx,
            );
        }
        if self.tabs.iter().any(|t| {
            t.id != tab.id
                && t.doc
                    .path
                    .as_deref()
                    .is_some_and(|p| storage::same_file(p, &target.path))
        }) {
            return self.warn(
                self.tr(
                    "目标文件已在其他标签中打开。",
                    "Destination is open in another tab.",
                )
                .into(),
                cx,
            );
        }
        #[cfg(windows)]
        let original = doc.path.as_ref() == Some(&target.path);
        self.pending_save = Some(target.path.clone());
        let tab = &mut self.tabs[index];
        let (id, rev) = (tab.id, tab.revision);
        let text = tab.editor.read(cx).text().clone();
        let baseline = text.clone();
        tab.saving = true;
        self.watch.cancel_read(id);
        cx.notify();
        let inspect = cx.background_spawn(async move { target.inspect() });
        cx.spawn_in(w, async move |weak, cx| {
            let result = match inspect.await {
                Err(e) => Err(e),
                Ok(target) => {
                    let Ok(approved) =
                        weak.update_in(cx, |this, w, _| approve_save(this, doc, &target, w))
                    else {
                        return;
                    };
                    match approved {
                        Some(doc) => {
                            cx.background_spawn(async move {
                                storage::write(&doc, target, &text.to_string())
                            })
                            .await
                        }
                        None => {
                            let _ = weak.update_in(cx, |this, w, cx| {
                                this.pending_save = None;
                                if let Some(index) = this.tabs.iter().position(|t| t.id == id) {
                                    this.tabs[index].saving = false;
                                    if this.watch.take_recheck(id) {
                                        this.read_again(index, false, None, w, cx);
                                    }
                                }
                                cx.notify();
                            });
                            return;
                        }
                    }
                }
            };
            let _ = weak.update_in(cx, |this, w, cx| {
                this.pending_save = None;
                let Some(index) = this.tabs.iter().position(|t| t.id == id) else {
                    return;
                };
                this.tabs[index].saving = false;
                let recheck = this.watch.take_recheck(id);
                if recheck && result.is_err() {
                    this.read_again(index, false, None, w, cx);
                }
                let tab = &mut this.tabs[index];
                match result {
                    #[cfg(windows)]
                    Err(e) if original && e.contains("(os error 5)") => {
                        this.offer_elevated(index, w, cx)
                    }
                    Err(e) => {
                        this.warn(format!("{} · {e}", this.tr("保存失败", "Save failed")), cx)
                    }
                    Ok(doc) => {
                        let path = doc.path.clone();
                        tab.baseline = Some(baseline);
                        tab.doc = doc;
                        tab.dirty = tab.revision != rev;
                        let state = tab.editor.read(cx);
                        let lang = language(tab.doc.path.as_deref(), state.text().len());
                        if state.language_name().as_ref() != lang {
                            tab.editor.update(cx, |s, cx| {
                                s.set_highlighter(lang, cx);
                                s.set_folding(lang != "text", w, cx);
                                s.set_indent_guides(lang != "text", w, cx);
                            });
                        }
                        let settled = !tab.dirty && !tab.editor.read(cx).is_composing();
                        // Invalidate pending equality checks against the old
                        // save point, particularly when Undo ran mid-save.
                        if tab.dirty {
                            tab.revision += 1;
                            this.count_words(id, w, cx);
                        }
                        this.watch.forget(id);
                        if let Some(path) = path {
                            this.remember(&path);
                        }
                        this.notice = None;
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
                        if let Some(batch) = batch
                            && (!close || settled)
                        {
                            this.run_batch(batch, w, cx);
                        }
                    }
                }
            });
        })
        .detach();
    }

    pub(super) fn request_close(&mut self, index: usize, w: &mut Window, cx: &mut Cx) {
        if let Some(tab) = self.tabs.get(index) {
            self.close_many(vec![tab.id], w, cx);
        }
    }

    pub(super) fn close_many(&mut self, ids: Vec<usize>, w: &mut Window, cx: &mut Cx) {
        self.run_batch(
            Batch {
                ids: ids.into(),
                close: true,
            },
            w,
            cx,
        );
    }

    pub(super) fn save_all(&mut self, w: &mut Window, cx: &mut Cx) {
        let ids = self.tabs.iter().filter(|t| t.dirty).map(|t| t.id).collect();
        self.run_batch(Batch { ids, close: false }, w, cx);
    }

    /// Resume by stable ID after a successful write. A failed/cancelled save,
    /// new input during close, or a cancelled close stops the whole batch.
    fn run_batch(&mut self, mut batch: Batch, w: &mut Window, cx: &mut Cx) {
        while let Some(id) = batch.ids.pop_front() {
            let Some(index) = self.tabs.iter().position(|t| t.id == id) else {
                continue;
            };
            if batch.close {
                self.tabs[index].protect_missing(cx);
            }
            let tab = &self.tabs[index];
            if tab.saving || self.composing(cx) {
                return self.warn(
                    self.tr(
                        "请等待保存完成或确认输入法候选。",
                        "Please wait for the save or finish composition.",
                    )
                    .into(),
                    cx,
                );
            }
            if tab.dirty {
                let save = if batch.close {
                    let answer = MessageDialog::new()
                        .set_parent(w)
                        .set_title("Runepad")
                        .set_level(MessageLevel::Warning)
                        .set_buttons(MessageButtons::YesNoCancel)
                        .set_description(format!(
                            "{}\n{}",
                            tab.name(),
                            self.tr(
                                "保存此文件的更改？选择“否”将放弃未保存内容。",
                                "Save changes? Choosing No discards unsaved edits."
                            )
                        ))
                        .show();
                    match answer {
                        MessageDialogResult::Yes => true,
                        MessageDialogResult::No => false,
                        _ => return,
                    }
                } else {
                    true
                };
                if save {
                    return self.save_next(index, false, batch.close, Some(batch), w, cx);
                }
            }
            if batch.close {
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
            tab.doc.encoding = label.into();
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
        self.watch.forget(self.tabs.remove(index).id);
        self.sync_watch();
        if self.tabs.is_empty() {
            return self.new_tab(w, cx);
        }
        let next = self.layout.active - usize::from(index < self.layout.active);
        self.activate(next.min(self.tabs.len() - 1), w, cx);
    }
}

fn approve_save(
    this: &Workspace,
    doc: Document,
    target: &storage::Target,
    w: &Window,
) -> Option<Document> {
    if target.confirm {
        // The native chooser can precede inspection by an arbitrary amount.
        // Confirm after hashing, then verify again just before replacement.
        let answer = MessageDialog::new()
            .set_parent(w)
            .set_title("Runepad")
            .set_description(format!(
                "{}\n{}",
                this.tr("确认替换现有文件？", "Replace the existing file?"),
                target.path.display()
            ))
            .set_buttons(MessageButtons::YesNo)
            .show();
        if !matches!(answer, MessageDialogResult::Yes) {
            return None;
        }
    }
    Some(doc)
}

#[cfg(test)]
mod tests {
    use super::Loaded;
    use crate::{session::Saved, storage};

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
        assert!(
            Loaded::from_disk(&file)
                .unwrap()
                .check_pending(None)
                .is_ok()
        );
    }

    #[test]
    fn missing_clean_tab_is_retryable_but_cannot_overwrite_a_later_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("work.txt");
        std::fs::write(&path, "original").unwrap();
        let (doc, _) = storage::read(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        let loaded = Loaded::restore(Saved {
            doc,
            draft: None,
            position: (4, 0),
        })
        .unwrap();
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
        let loaded = Loaded::restore(Saved {
            doc,
            draft: Some(String::new()),
            position: (0, 0),
        })
        .unwrap();
        assert!(loaded.dirty && loaded.text.is_empty());
        let target = storage::select(&loaded.doc, &file)
            .unwrap()
            .inspect()
            .unwrap();
        assert!(storage::write(&loaded.doc, target, &loaded.text).is_err());
    }
}
