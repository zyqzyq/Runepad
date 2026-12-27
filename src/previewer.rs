//! Ephemeral read-only tools. No preview creates an editable document,
//! grants write access, or participates in recovery and recent files.
use super::*;
use component::WindowExt;

mod compare;
mod find;
mod pages;
mod render;
mod search;
mod tail;

const MAX_DIFF_BYTES: usize = storage::OPEN_LIMIT as usize;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Tabs,
    Disk,
    Clipboard,
    LargeFile,
    Tail,
    Markdown,
}

#[derive(Clone, PartialEq, Eq)]
struct Source {
    id: usize,
    revision: u64,
    path: Option<PathBuf>,
    // Only a side read from disk depends on the file's current bytes.
    disk: Option<DiskSnapshot>,
}

#[derive(Clone, PartialEq, Eq)]
struct DiskSnapshot {
    fingerprint: String,
    unverified_checks: u64,
}

impl Source {
    fn new(tab: &Tab) -> Self {
        Self {
            id: tab.id,
            revision: tab.revision,
            path: tab.doc.path.clone(),
            disk: None,
        }
    }

    fn find<'a>(&self, tabs: &'a [Tab]) -> Option<&'a Tab> {
        tabs.iter()
            .find(|t| t.id == self.id && t.revision == self.revision && t.doc.path == self.path)
    }

    fn current(&self, s: &Workspace) -> bool {
        self.find(&s.tabs).is_some_and(|tab| {
            self.disk.as_ref().is_none_or(|disk| {
                s.watch
                    .disk_matches(tab, &disk.fingerprint, disk.unverified_checks)
            })
        })
    }
}

enum Before {
    Text(String),
    Buffer(Rope),
    Disk(Document),
}

impl Before {
    fn read(self, store: &Store) -> Result<(String, Option<String>), String> {
        match self {
            Self::Text(value) => Ok((value, None)),
            Self::Buffer(value) => Ok((value.to_string(), None)),
            Self::Disk(doc) => {
                let path = doc.path.as_deref().ok_or("Missing path.")?;
                if store.is_internal(path) {
                    return Err("会话保留路径。Reserved session path.".into());
                }
                let (loaded, text) = storage::restore_clean(&doc)?;
                if !loaded
                    .path
                    .as_deref()
                    .is_some_and(|p| watch::same_reload_path(path, p))
                {
                    return Err("路径指向已改变。The file path now points elsewhere.".into());
                }
                Ok((text, loaded.fingerprint))
            }
        }
    }
}

struct SideBySide {
    sources: Vec<Source>,
    left: String,
    right: String,
    model: Arc<compare::Comparison>,
    selected: usize,
}

struct Browser {
    path: PathBuf,
    focus: FocusHandle,
    find: Option<Box<find::FileFind>>,
    filter: Option<Box<tail::Panel>>,
    selection: tail::Selection,
    following: bool,
    paused: bool,
    page: Option<Arc<pages::Page>>,
    pending: Option<Arc<pages::Page>>,
    additions: Option<(usize, bool)>,
    error: Option<String>,
}

enum Content {
    Choose(Source),
    Diff(SideBySide),
    Browser(Browser),
    Markdown {
        source: Option<Source>,
        text: Option<SharedString>,
        limited: bool,
    },
    Loading,
    Error(String),
}

#[derive(Default)]
pub(super) struct Previewer {
    serial: u64,
    // On narrow windows keep the preview alive when the user requests the tree.
    pub(super) prefer_tree: bool,
    content: Option<Content>,
    task: Option<Task<()>>,
    scroll: UniformListScrollHandle,
    // Explicitly saved log filters live only for this window's lifetime.
    tail_rules: Vec<tail::Rule>,
}

impl Previewer {
    pub(super) fn is_open(&self) -> bool {
        self.content.is_some()
    }

    pub(super) fn width(&self, viewport: Size<Pixels>) -> Pixels {
        let ratio = match self.content {
            None => return px(0.),
            Some(Content::Diff(_) | Content::Loading) => 0.60,
            Some(Content::Choose(_)) => 0.36,
            _ => 0.47,
        };
        (viewport.width * ratio)
            .min(viewport.width - px(260.))
            .max(px(150.))
    }

    fn reset(&mut self, content: Option<Content>) -> u64 {
        self.serial = self.serial.wrapping_add(1);
        self.prefer_tree = false;
        self.task = None;
        self.content = content;
        self.scroll = UniformListScrollHandle::new();
        self.serial
    }

    fn receive_page(&mut self, result: Result<Option<pages::Page>, String>) -> bool {
        let Some(Content::Browser(b)) = &mut self.content else {
            return false;
        };
        match result {
            Ok(Some(page)) => {
                b.error = None;
                // Keep the displayed snapshot until its replacement has a
                // matching filter index. A click can still freeze this page.
                if (b.paused || b.filter.is_some())
                    && let Some(visible) = &b.page
                {
                    // Once a truncation/rotation has been observed, subsequent
                    // growth cannot safely be counted against the frozen page.
                    let replaced = b.pending.as_ref().is_some_and(|prior| {
                        b.additions.is_none()
                            || (page.stamp != prior.stamp && page.additions(prior).is_none())
                    });
                    b.additions = if replaced {
                        None
                    } else {
                        page.additions(visible)
                    };
                    b.pending = Some(Arc::new(page));
                } else {
                    b.selection = tail::Selection::default();
                    b.page = Some(Arc::new(page));
                    if b.following {
                        self.scroll.scroll_to_bottom();
                    }
                }
                true
            }
            Ok(None) => b.error.take().is_some(),
            Err(error) => {
                if b.error.as_ref() == Some(&error) {
                    return false;
                }
                b.error = Some(error);
                true
            }
        }
    }

    fn pause(&mut self, paused: bool) {
        if let Some(Content::Browser(b)) = &mut self.content
            && b.following
        {
            b.paused = paused;
            if !paused {
                b.selection = tail::Selection::default();
                b.advance_tail();
                self.scroll.scroll_to_bottom();
            }
        }
    }
}

impl Workspace {
    fn disk_source(&self, id: usize) -> Option<&Source> {
        let Some(Content::Diff(diff)) = &self.previewer.content else {
            return None;
        };
        diff.sources.iter().find(|s| s.id == id && s.disk.is_some())
    }

    pub(super) fn stale_disk_comparison(&self, id: usize) -> bool {
        self.disk_source(id)
            .is_some_and(|source| !source.current(self))
    }

    pub(super) fn compared_fingerprint(&self, id: usize) -> Option<String> {
        let source = self.disk_source(id).filter(|s| s.current(self))?;
        Some(source.disk.as_ref()?.fingerprint.clone())
    }

    pub(super) fn show_preview(&mut self, kind: Kind, w: &mut Window, cx: &mut Cx) {
        if self.loading
            || self.native_dialog
            || self.composing(cx)
            || w.has_active_dialog(cx)
            || self.navigator.is_some()
        {
            return;
        }
        self.title_menu = None;
        let Some(active) = self.tabs.get(self.layout.active) else {
            return;
        };
        if matches!(kind, Kind::LargeFile | Kind::Tail) {
            let following = kind == Kind::Tail;
            if following && let Some(path) = active.doc.path.clone() {
                self.open_read_only(path, true, w, cx);
                return;
            }
            let dialog = rfd::AsyncFileDialog::new()
                .set_parent(w)
                .set_title(self.tr("只读查看 UTF-8 文件", "View UTF-8 file read-only"));
            self.show_dialog(
                w,
                cx,
                async move { dialog.pick_file().await },
                move |s, file, w, cx| {
                    if let Some(file) = file {
                        s.open_read_only(file.path().to_owned(), following, w, cx);
                    }
                },
            );
            return;
        }
        if active.placeholder() {
            self.warn(
                self.tr("请先载入当前文件", "Load the current file first")
                    .into(),
                cx,
            );
            return;
        }
        match kind {
            Kind::Tabs => {
                self.previewer
                    .reset(Some(Content::Choose(Source::new(active))));
            }
            Kind::Disk => {
                if active.doc.path.is_none() {
                    self.warn(
                        self.tr("当前文档尚未保存到磁盘", "Save this document first")
                            .into(),
                        cx,
                    );
                    return;
                }
                let label = self.tr("磁盘版本", "Disk").to_owned();
                self.compare_with(label, Before::Disk(active.doc.clone()), None, cx);
            }
            Kind::Clipboard => {
                let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) else {
                    self.warn(
                        self.tr("剪贴板没有文本", "No text on the clipboard").into(),
                        cx,
                    );
                    return;
                };
                let label = self.tr("剪贴板", "Clipboard").to_owned();
                self.compare_with(label, Before::Text(text), None, cx);
            }
            Kind::Markdown => {
                if matches!(self.previewer.content, Some(Content::Markdown { .. })) {
                    if self.pane_widths(w.viewport_size()).1 == px(0.) {
                        self.previewer.prefer_tree = false;
                    } else {
                        self.previewer.reset(None);
                    }
                } else {
                    self.previewer.reset(Some(Content::Markdown {
                        source: None,
                        text: None,
                        limited: false,
                    }));
                    self.preview_edited(cx);
                }
            }
            Kind::LargeFile | Kind::Tail => return,
        }
        cx.notify();
    }

    pub(super) fn compare_history(
        &mut self,
        label: String,
        text: String,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        if self.loading || self.native_dialog || self.composing(cx) || w.has_active_dialog(cx) {
            return;
        }
        self.compare_with(label, Before::Text(text), None, cx);
    }

    fn compare_tab(&mut self, other: usize, cx: &mut Cx) {
        if self.composing(cx) || self.native_dialog {
            return;
        }
        let Some(Content::Choose(from)) = &self.previewer.content else {
            return;
        };
        if from.find(&self.tabs).is_none()
            || !self
                .tabs
                .get(self.layout.active)
                .is_some_and(|t| t.id == from.id)
        {
            self.previewer.reset(Some(Content::Error(
                self.tr(
                    "当前文档已改变，请重新选择",
                    "The current document changed. Choose again.",
                )
                .into(),
            )));
            cx.notify();
            return;
        }
        let Some(tab) = self.tabs.iter().find(|t| t.id == other && t.id != from.id) else {
            return;
        };
        let before = if tab.placeholder() {
            Before::Disk(tab.doc.clone())
        } else {
            Before::Buffer(tab.editor.read(cx).text().clone())
        };
        self.compare_with(tab.display_location(), before, Some(Source::new(tab)), cx);
    }

    fn compare_with(&mut self, left: String, before: Before, other: Option<Source>, cx: &mut Cx) {
        let Some(active) = self
            .tabs
            .get(self.layout.active)
            .filter(|t| !t.placeholder())
        else {
            return;
        };
        let right = active.display_location();
        let disk_id = other.as_ref().map_or(active.id, |source| source.id);
        let unverified_checks = self.watch.unverified_checks(disk_id);
        let mut sources = vec![Source::new(active)];
        sources.extend(other);
        let after = active.editor.read(cx).text().clone();
        let store = self.store.clone();
        let serial = self.previewer.reset(Some(Content::Loading));
        let task = cx.background_spawn(async move {
            let too_long = match &before {
                Before::Text(text) => text.len() > MAX_DIFF_BYTES,
                Before::Buffer(rope) => rope.len() > MAX_DIFF_BYTES,
                Before::Disk(_) => false,
            };
            if too_long || after.len() > MAX_DIFF_BYTES {
                return Err("每侧对比上限为 10 MiB / Compare up to 10 MiB per side".to_string());
            }
            let (before, disk_fingerprint) = before.read(&store)?;
            let model = compare::Comparison::build(before, after.to_string())?;
            Ok((model, disk_fingerprint))
        });
        self.previewer.task = Some(cx.spawn(async move |weak, cx| {
            let model = task.await;
            let _ = weak.update(cx, |s, cx| {
                if s.previewer.serial != serial {
                    return;
                }
                let result = if sources.iter().any(|key| key.find(&s.tabs).is_none()) {
                    Content::Error(
                        s.tr("文档已改变，请重新对比", "Document changed. Compare again.")
                            .into(),
                    )
                } else {
                    match model {
                        Err(e) => Content::Error(e),
                        Ok((model, disk_fingerprint)) => {
                            // Disk is either the active tab's backing file or
                            // the second tab's deferred body in a tab comparison.
                            if let Some(source) = sources.last_mut() {
                                source.disk = disk_fingerprint.map(|fingerprint| DiskSnapshot {
                                    fingerprint,
                                    unverified_checks,
                                });
                            }
                            if let Some(&first) = model.hunks.first() {
                                s.previewer
                                    .scroll
                                    .scroll_to_item_strict(first, ScrollStrategy::Center);
                            }
                            Content::Diff(SideBySide {
                                sources,
                                left,
                                right,
                                model: Arc::new(model),
                                selected: 0,
                            })
                        }
                    }
                };
                s.previewer.content = Some(result);
                s.previewer.task = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn move_hunk(&mut self, next: bool, cx: &mut Cx) {
        let Some(Content::Diff(diff)) = &mut self.previewer.content else {
            return;
        };
        let count = diff.model.hunks.len();
        if count == 0 {
            return;
        }
        diff.selected = (diff.selected + if next { 1 } else { count - 1 }) % count;
        self.previewer
            .scroll
            .scroll_to_item_strict(diff.model.hunks[diff.selected], ScrollStrategy::Center);
        cx.notify();
    }

    pub(super) fn open_read_only(
        &mut self,
        path: PathBuf,
        following: bool,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        if self.composing(cx) {
            return;
        }
        let location = if following {
            pages::Location::End
        } else {
            pages::Location::Offset(0)
        };
        self.browse_file(path, location, following, cx);
        if !self.explore.visible()
            && self.navigator.is_none()
            && let Some(Content::Browser(b)) = &self.previewer.content
        {
            b.focus.focus(w, cx);
        }
    }

    fn browse_file(
        &mut self,
        path: PathBuf,
        location: pages::Location,
        following: bool,
        cx: &mut Cx,
    ) {
        if self.composing(cx) {
            return;
        }
        let focus = match &self.previewer.content {
            Some(Content::Browser(b)) if b.path == path => b.focus.clone(),
            _ => cx.focus_handle(),
        };
        let serial = self.previewer.reset(Some(Content::Browser(Browser {
            path: path.clone(),
            focus,
            find: None,
            filter: None,
            selection: tail::Selection::default(),
            following,
            paused: false,
            page: None,
            pending: None,
            additions: None,
            error: None,
        })));
        let store = self.store.clone();
        let reserved = self.tr("会话保留路径", "Reserved session path");
        // Polling is independent of document watch registrations. Cancelling
        // this task cannot stop monitoring an editable tab for the same path.
        self.previewer.task = Some(cx.spawn(async move |weak, cx| {
            let mut previous = None;
            loop {
                let input = path.clone();
                let store = store.clone();
                let result = cx
                    .background_spawn(async move {
                        if store.is_internal(&input) {
                            return Err(reserved.to_owned());
                        }
                        pages::read(&input, location, previous).map_err(|error| error.to_string())
                    })
                    .await;
                match &result {
                    Ok(Some(page)) => previous = Some(page.stamp),
                    Err(_) => previous = None,
                    Ok(None) => (),
                }
                let keep = weak.update(cx, |s, cx| {
                    if s.previewer.serial != serial {
                        return false;
                    }
                    if s.previewer.receive_page(result) {
                        s.refresh_log_filter(cx);
                        cx.notify();
                    }
                    following
                });
                if !matches!(keep, Ok(true)) {
                    break;
                }
                cx.background_executor()
                    .timer(Duration::from_millis(700))
                    .await;
            }
        }));
        cx.notify();
    }

    /// Called before painting. A revision check is cheap, including during
    /// scroll. Only the settled immutable revision is converted to Markdown.
    pub(super) fn preview_edited(&mut self, cx: &mut Cx) {
        // A discarded scratch must not survive in a comparison after its
        // original tab closes. Revisions can change while both sources
        // remain open, which is surfaced as the snapshot indicator instead.
        let closed = |src: &Source| !self.tabs.iter().any(|tab| tab.id == src.id);
        match &self.previewer.content {
            Some(Content::Diff(diff)) if diff.sources.iter().any(closed) => {
                self.previewer.reset(None);
                return;
            }
            Some(Content::Choose(source)) if closed(source) => {
                self.previewer.reset(None);
                return;
            }
            _ => (),
        }
        let Some(Content::Markdown {
            source,
            text,
            limited,
        }) = &mut self.previewer.content
        else {
            return;
        };
        let Some(tab) = self.tabs.get(self.layout.active) else {
            self.previewer.reset(None);
            return;
        };
        if tab.placeholder() {
            *source = None;
            *text = None;
            *limited = false;
            self.previewer.task = None;
            return;
        }
        // Saving a new encoding or EOL format can cross the on-disk limit
        // without changing the path, buffer or revision.
        let editor = tab.editor.read(cx);
        let over_limit = tab.doc.large_on_disk || editor.text().len() >= LARGE;
        if editor.is_composing()
            || (*limited == over_limit
                && source.as_ref().is_some_and(|s| {
                    s.id == tab.id && s.revision == tab.revision && s.path == tab.doc.path
                }))
        {
            return;
        }
        let key = Source::new(tab);
        if source.as_ref().is_none_or(|s| s.id != tab.id) {
            *text = None;
        }
        *source = Some(key.clone());
        *limited = over_limit;
        if *limited {
            *text = None;
            self.previewer.task = None;
            return;
        }
        let rope = editor.text().clone();
        let serial = self.previewer.serial;
        let wait = cx.background_executor().timer(Duration::from_millis(160));
        self.previewer.task = Some(cx.spawn(async move |weak, cx| {
            wait.await;
            let next = cx.background_spawn(async move { rope.to_string() }).await;
            let _ = weak.update(cx, |s, cx| {
                if s.previewer.serial != serial || key.find(&s.tabs).is_none() {
                    return;
                }
                if let Some(Content::Markdown {
                    source,
                    text,
                    limited: false,
                }) = &mut s.previewer.content
                    && source.as_ref() == Some(&key)
                {
                    *text = Some(next.into());
                    s.previewer.task = None;
                    cx.notify();
                }
            });
        }));
    }
}

#[cfg(all(test, feature = "ui-tests"))]
mod ui_tests;
