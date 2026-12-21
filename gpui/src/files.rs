use super::*;
use rfd::{FileDialog, MessageButtons, MessageDialog, MessageDialogResult, MessageLevel};

struct Loaded {
    doc: Document,
    text: String,
    dirty: bool,
    pos: (u32, u32),
}

impl Loaded {
    fn check_pending(self, pending: Option<&Path>) -> Result<Self, String> {
        if pending.is_some() && self.doc.path.as_deref() == pending {
            return Err("目标文件正在保存，请稍后重试。".into());
        }
        Ok(self)
    }

    fn from_disk(path: &Path) -> Result<Self, String> {
        let (doc, text) = storage::read(path)?;
        Ok(Self {
            doc,
            text,
            dirty: false,
            pos: (0, 0),
        })
    }

    fn restore(tab: Saved<String>) -> Result<Self, String> {
        let (doc, text, dirty) = match (tab.draft, tab.doc.path.as_deref()) {
            (Some(text), _) => (tab.doc, text, true),
            (None, Some(path)) => {
                let (doc, text) = storage::read(path)?;
                (doc, text, false)
            }
            (None, None) => (tab.doc, String::new(), false),
        };
        Ok(Self {
            doc,
            text,
            dirty,
            pos: tab.position,
        })
    }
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
                let mut active = 0;
                for (i, res) in restored.into_iter().enumerate() {
                    match res {
                        Ok(t) => {
                            if i == this.layout.active {
                                active = this.tabs.len();
                            }
                            this.append(t.doc, t.text, t.dirty, t.pos, w, cx);
                        }
                        Err(e) => this.warn(format!("无法恢复文件 · {e}"), cx),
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
                        self.warn("文件由会话管理器使用，无法打开。".into(), cx);
                        continue;
                    }
                    if let Some(i) = self.tabs.iter().position(|tab| tab.doc.path == t.doc.path) {
                        active = Some(i);
                        continue;
                    }
                    if self.tabs.len() == 1
                        && self.tabs[0].doc.path.is_none()
                        && !self.tabs[0].dirty
                        && !self.tabs[0].saving
                        && self.tabs[0].editor.read(cx).text().len() == 0
                        && !self.composing(cx)
                    {
                        self.tabs.clear();
                    }
                    active = Some(self.tabs.len());
                    self.append(t.doc, t.text, false, t.pos, w, cx);
                }
                Err(e) => self.warn(e, cx),
            }
        }
        if let Some(i) = active {
            self.activate(i, w, cx);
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
        if let Some(paths) = FileDialog::new().set_parent(w).pick_files() {
            self.open(paths, w, cx);
        }
    }

    pub(super) fn save(
        &mut self,
        index: usize,
        save_as: bool,
        close: bool,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        let Some(tab) = self.tabs.get(index) else {
            return;
        };
        if self.tabs.iter().any(|t| t.saving) || self.composing(cx) {
            self.warn("请等待保存完成或确认输入法候选。".into(), cx);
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
            return self.warn("此路径由会话管理器使用，请另选保存位置。".into(), cx);
        }
        if self
            .tabs
            .iter()
            .any(|t| t.id != tab.id && t.doc.path.as_ref() == Some(&target.path))
        {
            return self.warn("目标文件已在其他标签中打开。".into(), cx);
        }
        self.pending_save = Some(target.path.clone());
        let tab = &mut self.tabs[index];
        let (id, rev) = (tab.id, tab.revision);
        let text = tab.editor.read(cx).text().clone();
        tab.saving = true;
        cx.notify();
        let inspect = cx.background_spawn(async move { target.inspect() });
        cx.spawn_in(w, async move |weak, cx| {
            let result = match inspect.await {
                Err(e) => Err(e),
                Ok(target) => {
                    let Ok(approved) = weak.update_in(cx, |_, w, _| approve_save(doc, &target, w))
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
                            let _ = weak.update_in(cx, |this, _, cx| {
                                this.pending_save = None;
                                if let Some(t) = this.tabs.iter_mut().find(|t| t.id == id) {
                                    t.saving = false;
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
                let tab = &mut this.tabs[index];
                tab.saving = false;
                match result {
                    Err(e) => this.warn(format!("保存失败 · {e}"), cx),
                    Ok(doc) => {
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
                        this.notice = None;
                        if close && !tab.dirty && !tab.editor.read(cx).is_composing() {
                            this.remove(index, w, cx);
                        } else {
                            this.sync_title(w);
                            this.schedule(cx);
                            cx.notify();
                        }
                    }
                }
            });
        })
        .detach();
    }

    pub(super) fn request_close(&mut self, index: usize, w: &mut Window, cx: &mut Cx) {
        let Some(tab) = self.tabs.get(index) else {
            return;
        };
        if tab.saving || tab.editor.read(cx).is_composing() {
            self.warn("请等待保存完成或确认输入法候选。".into(), cx);
            return;
        }
        if tab.dirty {
            let answer = MessageDialog::new()
                .set_parent(w)
                .set_title("Runepad")
                .set_level(MessageLevel::Warning)
                .set_buttons(MessageButtons::YesNoCancel)
                .set_description(format!(
                    "保存对「{}」的更改？\n选择“否”将放弃此标签的未保存内容。",
                    tab.name()
                ))
                .show();
            match answer {
                MessageDialogResult::Yes => return self.save(index, false, true, w, cx),
                MessageDialogResult::No => (),
                _ => return,
            }
        }
        self.remove(index, w, cx);
    }

    fn remove(&mut self, index: usize, w: &mut Window, cx: &mut Cx) {
        self.tabs.remove(index);
        if self.tabs.is_empty() {
            return self.new_tab(w, cx);
        }
        let next = self.layout.active - usize::from(index < self.layout.active);
        self.activate(next.min(self.tabs.len() - 1), w, cx);
    }
}

fn approve_save(mut doc: Document, target: &storage::Target, w: &Window) -> Option<Document> {
    if target.confirm {
        // The native chooser can precede inspection by an arbitrary amount.
        // Confirm after hashing, then verify again just before replacement.
        let answer = MessageDialog::new()
            .set_parent(w)
            .set_title("Runepad")
            .set_description(format!("确认替换现有文件？\n{}", target.path.display()))
            .set_buttons(MessageButtons::YesNo)
            .show();
        if !matches!(answer, MessageDialogResult::Yes) {
            return None;
        }
    }
    if !doc.encoding.starts_with("UTF-8") && doc.path.as_ref() != Some(&target.path) {
        let answer = MessageDialog::new()
            .set_parent(w)
            .set_title("Runepad")
            .set_description(format!("另存为 UTF-8？选择“否”将保留 {}。", doc.encoding))
            .set_buttons(MessageButtons::YesNoCancel)
            .show();
        match answer {
            MessageDialogResult::Yes => doc.encoding = "UTF-8".to_string(),
            MessageDialogResult::No => (),
            _ => return None,
        }
    }
    Some(doc)
}

#[cfg(test)]
mod tests {
    use super::Loaded;
    use crate::{session::Saved, storage};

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
