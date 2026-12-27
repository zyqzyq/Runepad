//! Observe parent directories so editor saves using rename also trigger events.
//! Disk I/O runs off the UI thread. A stale read never replaces newer input.
use super::*;
use component::input::RopeExt;
mod resolve;
use notify::{EventKind, RecursiveMode, Watcher};
use rfd::{AsyncMessageDialog, MessageButtons, MessageDialogResult, MessageLevel};
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    sync::atomic::{AtomicBool, Ordering},
};

mod opening;
mod reads;
pub(super) use opening::Opening;
use reads::{Completion, Reads};

struct Registration {
    dirs: HashSet<PathBuf>,
    // Initial tabs already have a staggered startup probe. Keep later additions
    // even if the listener drains several plans before installing the first.
    added: HashSet<PathBuf>,
    // A removed directory may have been recreated at the same path before
    // the event batch arrives. Its former OS watch is no longer usable.
    rearm: HashSet<PathBuf>,
}

impl Registration {
    fn merge(&mut self, newer: Self) {
        self.dirs = newer.dirs;
        self.added.extend(newer.added);
        self.rearm.extend(newer.rearm);
    }
}

#[derive(Default)]
pub(super) struct Monitor {
    registrations: Option<async_channel::Sender<Registration>>,
    // Requested paths. Only the background listener knows which OS handles
    // are live and which directories need an ancestor as a fallback.
    subscribed: HashSet<PathBuf>,
    openings: opening::Openings,
    reads: Reads,
    // The disk fingerprint identifies the conflict shown to the user.
    // Repeated notifications for identical bytes are the same conflict.
    conflicts: HashMap<usize, Conflict>,
    unavailable: HashSet<usize>,
    // Legacy drafts have no trusted baseline. A recheck can invalidate a
    // comparison (including one in flight) without authorizing a save.
    unverified_checks: HashMap<usize, u64>,
}

struct ReadFailure {
    message: String,
    over_open_limit: bool,
    protect: bool,
}

impl Tab {
    // The observed disk state is transient. Only adding a draft changes the
    // session and must interrupt exit, even on a continuously changing log.
    fn retain_as_draft(&mut self) -> bool {
        self.baseline = None;
        let newly_dirty = !self.dirty;
        self.dirty = true;
        newly_dirty
    }
}

#[derive(Clone, PartialEq)]
struct Conflict {
    fingerprint: Option<String>,
    kept: bool,
}

impl Monitor {
    pub(super) fn begin_open(&mut self) -> Opening {
        self.openings.begin()
    }

    fn subscribe(&mut self, dirs: HashSet<PathBuf>, startup: bool) {
        if !startup && dirs == self.subscribed {
            return;
        }
        let added = if startup {
            HashSet::new()
        } else {
            dirs.difference(&self.subscribed).cloned().collect()
        };
        self.subscribed = dirs;
        self.send_registration(added, HashSet::new());
    }

    fn register(&self, rearm: HashSet<PathBuf>) {
        self.send_registration(HashSet::new(), rearm);
    }

    fn send_registration(&self, added: HashSet<PathBuf>, rearm: HashSet<PathBuf>) {
        if let Some(tx) = &self.registrations {
            let _ = tx.try_send(Registration {
                dirs: self.subscribed.clone(),
                added,
                rearm,
            });
        }
    }

    pub(super) fn reading(&self, id: usize) -> bool {
        self.reads.reading(id)
    }

    pub(super) fn reloading(&self, id: usize) -> bool {
        self.reads.reloading(id)
    }

    // A conflict changes the observed disk bytes without moving the editor's
    // revision or the fingerprint used to authorize its next save.
    pub(super) fn disk_matches(&self, tab: &Tab, fingerprint: &str, checks: u64) -> bool {
        !self.unavailable.contains(&tab.id)
            && self.unverified_checks(tab.id) == checks
            && self
                .conflicts
                .get(&tab.id)
                .and_then(|c| c.fingerprint.as_deref())
                .or(tab.doc.fingerprint.as_deref())
                .is_none_or(|known| known == fingerprint)
    }

    pub(super) fn unverified_checks(&self, id: usize) -> u64 {
        self.unverified_checks.get(&id).copied().unwrap_or_default()
    }

    fn invalidate_unverified(&mut self, id: usize) {
        let checks = self.unverified_checks.entry(id).or_default();
        *checks = checks.wrapping_add(1);
    }

    pub fn mark_unavailable(&mut self, id: usize) {
        self.unavailable.insert(id);
    }

    pub fn cancel_read(&mut self, id: usize) {
        self.reads.cancel_for_save(id);
    }

    pub fn take_recheck(&mut self, id: usize) -> bool {
        self.reads.take_recheck(id)
    }

    fn reload_is_current(&self, id: usize, shown: Option<&Conflict>) -> bool {
        !self.reading(id) && self.conflicts.get(&id) == shown
    }

    // Acknowledging a conflict must never change the document's write baseline.
    // Ignore later watcher events for those bytes until an explicit reopen.
    fn record_conflict(&mut self, id: usize, fingerprint: Option<String>) {
        if self
            .conflicts
            .get(&id)
            .is_some_and(|old| old.fingerprint == fingerprint)
        {
            return;
        }
        self.conflicts.insert(
            id,
            Conflict {
                fingerprint,
                kept: false,
            },
        );
    }

    pub(super) fn reopen(&mut self, id: usize) {
        self.conflicts.remove(&id);
    }

    pub fn forget(&mut self, id: usize) {
        self.reads.forget(id);
        self.conflicts.remove(&id);
        self.unavailable.remove(&id);
        self.unverified_checks.remove(&id);
    }
}

enum Event {
    Disk(notify::Event),
    Registered(HashSet<PathBuf>),
    Recovered(PathBuf),
    Warning(String),
}

pub(super) enum Probe {
    Deferred,
    AfterRegistration(async_channel::Receiver<()>),
}

#[derive(Default)]
struct Watches {
    active: HashSet<PathBuf>,
    // A tab can outlive every tree root. Keep the nearest watchable
    // ancestor until the tab's actual parent becomes available again.
    missing: HashMap<PathBuf, Option<PathBuf>>,
}

impl Watches {
    fn attach<'a>(
        &mut self,
        watcher: &mut impl Watcher,
        candidates: impl Iterator<Item = &'a Path>,
        error: &mut Option<notify::Error>,
    ) -> Option<&'a Path> {
        for path in candidates {
            if self.active.contains(path) {
                return Some(path);
            }
            // notify also accepts files. A file at a former directory's
            // path cannot report when its children return.
            if !path.is_dir() {
                continue;
            }
            match watcher.watch(path, RecursiveMode::NonRecursive) {
                Ok(()) => {
                    self.active.insert(path.to_owned());
                    return Some(path);
                }
                Err(e) => {
                    error.get_or_insert(e);
                }
            }
        }
        None
    }

    fn update(&mut self, watcher: &mut impl Watcher, plan: Registration, emit: &impl Fn(Event)) {
        for path in &plan.rearm {
            if self.active.remove(path) {
                let _ = watcher.unwatch(path);
            }
            if let Some(Some(parent)) = self.missing.get(path)
                && !plan.dirs.contains(parent)
                && self.active.remove(parent)
            {
                let _ = watcher.unwatch(parent);
            }
        }

        // A file may change between its read (or Save As) and the OS watch
        // taking effect. Existing missing paths have their own recovery event.
        let mut checks = plan.added;
        checks.extend(plan.rearm);
        checks.retain(|dir| plan.dirs.contains(dir) && !self.missing.contains_key(dir));
        let mut missing = HashMap::new();
        let mut keep = plan.dirs;
        for dir in &keep {
            if self.active.contains(dir) && !self.missing.contains_key(dir) {
                continue;
            }
            let mut error = None;
            let mut found = self.attach(watcher, dir.ancestors(), &mut error);
            // A missing child might have appeared before the fallback was
            // installed. Catch up once, then wait for actual disk events.
            let fallback = found != Some(dir.as_path());
            if fallback
                && error.is_none()
                && let Some(parent) = found
            {
                let closer = dir.ancestors().take_while(|p| *p != parent);
                found = self.attach(watcher, closer, &mut error).or(found);
            }
            if found == Some(dir.as_path()) {
                if fallback || self.missing.contains_key(dir) {
                    emit(Event::Recovered(dir.clone()));
                }
            } else {
                if !self.missing.contains_key(dir)
                    && let Some(e) = error
                {
                    emit(Event::Warning(e.to_string()));
                }
                missing.insert(dir.clone(), found.map(Path::to_owned));
            }
        }
        keep.extend(missing.values().flatten().cloned());
        self.active.retain(|path| {
            if keep.contains(path) {
                return true;
            }
            let _ = watcher.unwatch(path);
            false
        });
        self.missing = missing;
        if !checks.is_empty() {
            emit(Event::Registered(checks));
        }
    }
}

async fn listen(
    dirs: async_channel::Receiver<Registration>,
    events: async_channel::Sender<Event>,
    overflow: Arc<AtomicBool>,
    registered: async_channel::Sender<()>,
) -> Result<(), String> {
    // Synthetic recovery events need the same overflow signal as filesystem
    // notifications. A missed recovery may be the last event for that path.
    let emit = move |message| {
        if events.try_send(message).is_err() {
            overflow.store(true, Ordering::Release);
        }
    };
    let emit_disk = emit.clone();
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        let message = match event {
            Ok(e) if matches!(e.kind, EventKind::Access(_)) => return,
            Ok(e) => Event::Disk(e),
            Err(e) => Event::Warning(e.to_string()),
        };
        emit_disk(message);
    })
    .map_err(|e| e.to_string())?;
    let mut watches = Watches::default();
    let mut ready = Some(registered);
    while let Ok(mut next) = dirs.recv().await {
        while let Ok(newer) = dirs.try_recv() {
            next.merge(newer);
        }
        watches.update(&mut watcher, next, &emit);
        if let Some(tx) = ready.take() {
            let _ = tx.try_send(());
        }
    }
    Ok(())
}

#[derive(Default)]
struct Changes {
    all: bool,
    paths: HashSet<PathBuf>,
    folders: HashSet<PathBuf>,
    replaced: HashSet<PathBuf>,
    registered: HashSet<PathBuf>,
    recovered: HashSet<PathBuf>,
    warning: Option<String>,
}

impl Changes {
    fn add(&mut self, event: Event) {
        let event = match event {
            Event::Disk(e) => e,
            Event::Registered(dirs) => {
                self.registered
                    .extend(dirs.into_iter().map(|dir| event_key(&dir).into_owned()));
                return;
            }
            Event::Recovered(dir) => {
                self.recovered.insert(event_key(&dir).into_owned());
                return;
            }
            Event::Warning(e) => {
                self.warning = Some(e);
                self.all = true;
                return;
            }
        };
        self.all |= event.need_rescan() || event.paths.is_empty();
        let listing_changed = !matches!(
            event.kind,
            EventKind::Modify(notify::event::ModifyKind::Data(_))
        );
        let replaced = matches!(
            event.kind,
            EventKind::Create(_)
                | EventKind::Remove(_)
                | EventKind::Modify(notify::event::ModifyKind::Name(_))
        );
        for path in event.paths {
            #[cfg(windows)]
            let path = event_key(&path).into_owned();
            if listing_changed && let Some(parent) = path.parent() {
                self.folders.insert(parent.to_owned());
            }
            if replaced {
                self.replaced.insert(path.clone());
            }
            self.paths.insert(path);
        }
    }

    fn matches(&self, path: &Path) -> bool {
        let key = event_key(path);
        self.all
            || self.paths.contains(key.as_ref())
            || self.replaced_key(&key)
            || key
                .parent()
                .is_some_and(|p| self.recovered.contains(p) || self.registered.contains(p))
    }

    fn listing_changed(&self, path: &Path) -> bool {
        let key = event_key(path);
        self.all
            || self.paths.contains(key.as_ref())
            || self.folders.contains(key.as_ref())
            || self.replaced_key(&key)
            || self.recovered.contains(key.as_ref())
    }

    fn replaced(&self, path: &Path) -> bool {
        self.replaced_key(&event_key(path))
    }

    // A single rename of an ancestor invalidates the entire subtree, even
    // when its direct children's names are identical after the replacement.
    fn replaced_key(&self, key: &Path) -> bool {
        !self.replaced.is_empty() && key.ancestors().any(|p| self.replaced.contains(p))
    }
}

// Backends can report paths without Windows' verbatim prefix. Normalize
// event keys once per path, not once per pair of event and expanded folder.
fn event_key(path: &Path) -> Cow<'_, Path> {
    #[cfg(windows)]
    {
        Cow::Owned(session::recent_key(path).into())
    }
    #[cfg(not(windows))]
    Cow::Borrowed(path)
}

#[derive(Debug, PartialEq)]
enum Action {
    Ignore,
    Conflict,
    Reload,
}

// Windows returns the extended-length spelling from canonicalize(). A
// legacy path whose directory did not yet exist can lack that prefix.
// Keep the comparison case-sensitive, including on case-sensitive NTFS.
pub(super) fn same_reload_path(expected: &Path, canonical: &Path) -> bool {
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        if expected == canonical {
            return true;
        }
        let mut left = expected.components();
        let mut right = canonical.components();
        let (Some(Component::Prefix(a)), Some(Component::Prefix(b))) = (left.next(), right.next())
        else {
            return false;
        };
        let same_root = match (a.kind(), b.kind()) {
            (Prefix::Disk(x), Prefix::VerbatimDisk(y)) => x == y,
            (Prefix::UNC(x, s), Prefix::VerbatimUNC(y, t)) => x == y && s == t,
            _ => false,
        };
        same_root && left.eq(right)
    }
    #[cfg(not(windows))]
    {
        expected == canonical
    }
}

fn decide(same_bytes: bool, stale: bool, dirty: bool, explicit: bool, emptied: bool) -> Action {
    if same_bytes && !explicit {
        return Action::Ignore;
    }
    // A truncate followed by a delayed or failed external write can leave
    // the editor holding the only remaining copy, even for a clean tab.
    if stale || ((dirty || emptied) && !explicit) {
        return Action::Conflict;
    }
    Action::Reload
}

impl Workspace {
    pub(super) fn start_watch(&mut self, w: &mut Window, cx: &mut Cx) {
        let (tx, rx) = async_channel::unbounded();
        let (events, incoming) = async_channel::bounded(256);
        let overflow = Arc::new(AtomicBool::new(false));
        self.watch.registrations = Some(tx);
        self.watch.subscribe(self.watch_dirs(), true);
        let (registered, ready) = async_channel::bounded(1);
        self.probe_tabs(Probe::AfterRegistration(ready), w, cx);
        let full = overflow.clone();
        cx.background_spawn(async move {
            if let Err(e) = listen(rx, events.clone(), full, registered).await {
                let _ = events.send(Event::Warning(e)).await;
            }
        })
        .detach();
        cx.spawn_in(w, async move |weak, cx| {
            while let Ok(first) = incoming.recv().await {
                cx.background_executor()
                    .timer(Duration::from_millis(180))
                    .await;
                let mut changes = Changes::default();
                changes.add(first);
                for _ in 0..256 {
                    let Ok(event) = incoming.try_recv() else {
                        break;
                    };
                    changes.add(event);
                }
                changes.all |= overflow.swap(false, Ordering::AcqRel);
                if weak
                    .update_in(cx, |this, w, cx| this.changed(changes, w, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }

    pub(super) fn sync_watch(&mut self) {
        if self.watch.registrations.is_some() {
            self.watch.subscribe(self.watch_dirs(), false);
        }
    }

    fn watch_dirs(&self) -> HashSet<PathBuf> {
        let mut dirs: HashSet<_> = self
            .tabs
            .iter()
            .filter_map(|tab| tab.doc.path.as_deref()?.parent().map(Path::to_owned))
            .collect();
        dirs.extend(self.tree.visible_dirs());
        // If an expanded root disappeared, its parent can report the new
        // directory even though watching the missing path itself would fail.
        dirs.extend(
            self.tree
                .unavailable_dirs()
                .filter_map(|p| p.parent().map(Path::to_owned)),
        );
        dirs
    }

    fn changed(&mut self, changes: Changes, w: &mut Window, cx: &mut Cx) {
        // Overflow or a backend rescan can lose the only rename event for a
        // directory. Reopen those handles too. A failed registration emits
        // a warning, which must never schedule another unconditional retry.
        if changes.all && changes.warning.is_none() {
            self.watch.register(self.watch.subscribed.clone());
        } else if self.watch.registrations.is_some() && !changes.replaced.is_empty() {
            let rearm: HashSet<_> = self
                .watch
                .subscribed
                .iter()
                .filter(|p| changes.replaced(p))
                .cloned()
                .collect();
            if !rearm.is_empty() {
                self.watch.register(rearm);
            }
        }
        // The same path can be both an expanded subfolder and a separate
        // root. One refresh dispatch updates every visible occurrence.
        let visible = self
            .tree
            .visible_dirs()
            .chain(self.tree.unavailable_dirs())
            .filter(|p| changes.listing_changed(p))
            .collect::<HashSet<_>>();
        for path in visible {
            self.refresh_visible(&path, cx);
        }
        if let Some(e) = &changes.warning {
            self.warn(
                format!("{} · {e}", self.tr("监听异常", "File watch error")),
                cx,
            );
        }
        // Until Save As commits, doc.path still names the source. An event
        // for the destination can be delivered before the write callback.
        let destination_changed = self
            .pending_save
            .as_deref()
            .is_some_and(|path| changes.matches(path));
        for i in 0..self.tabs.len() {
            let tab = &self.tabs[i];
            if tab.saving && destination_changed {
                self.watch.reads.recheck(tab.id);
            } else if tab.doc.path.as_deref().is_some_and(|p| changes.matches(p)) {
                self.read_again(i, false, None, w, cx);
            }
        }
        self.watch.openings.record(changes);
    }

    pub(super) fn check_conflict(&mut self, _w: &mut Window, cx: &mut Cx) {
        let Some(tab) = self.tabs.get(self.layout.active) else {
            return;
        };
        if tab.awaiting_restore() {
            return;
        }
        if tab.dirty && tab.doc.path.is_some() && tab.doc.fingerprint.is_none() {
            // The first-run import notice also gives the backup location.
            if self.notice.is_some() && tab.revision == 0 {
                return;
            }
            self.warn(
                self.tr(
                    "无法验证草稿的原文件。请另存到其他位置，或确认放弃草稿后重新加载。",
                    "Cannot verify this draft's original file. Save As elsewhere, or confirm discard and reload.",
                )
                .into(),
                cx,
            );
            return;
        }
        if self.watch.unavailable.contains(&tab.id) {
            if tab.placeholder() {
                self.warn(
                    format!(
                        "{} · {}",
                        tab.name(),
                        self.tr(
                            "文件未加载，标签只读。请从磁盘重新加载。",
                            "File unavailable. This tab is read only. Reload it from disk.",
                        )
                    ),
                    cx,
                );
                return;
            }
            self.warn(
                self.tr(
                    "磁盘文件不可读。请重试加载或另存到其他位置。",
                    "File unavailable. Retry reload or save to a different location.",
                )
                .into(),
                cx,
            );
            return;
        }
        if tab.doc.eol == "Mixed" && !self.watch.conflicts.contains_key(&tab.id) {
            self.warn(
                self.tr(
                    "文件含混合换行。保存前请从格式菜单选择换行符。",
                    "Mixed line endings. Choose a line ending in Format before saving.",
                )
                .into(),
                cx,
            );
            return;
        }
        if self.watch.conflicts.contains_key(&tab.id) {
            // A non-modal banner belongs to the conflicting tab. It never
            // steals keyboard focus from preedit, a picker or another tab.
            cx.notify();
        }
    }

    pub(super) fn reload(&mut self, encoding: Option<&str>, w: &mut Window, cx: &mut Cx) {
        let Some(tab) = self.tabs.get(self.layout.active) else {
            return;
        };
        if self.native_dialog || tab.doc.path.is_none() || tab.saving || self.composing(cx) {
            return self.warn(
                self.tr(
                    "当前无法重新加载此文件。",
                    "Cannot reload this document right now.",
                )
                .into(),
                cx,
            );
        }
        if tab.dirty {
            return self.confirm_reload(encoding, w, cx);
        }
        if tab.placeholder() {
            tab.editor.focus_handle(cx).focus(w, cx);
        }
        self.read_again(self.layout.active, true, encoding, w, cx);
    }

    fn confirm_reload(&mut self, encoding: Option<&str>, w: &mut Window, cx: &mut Cx) {
        let tab = &self.tabs[self.layout.active];
        let (id, path) = (tab.id, tab.doc.path.clone());
        let shown = self.watch.conflicts.get(&id).cloned();
        let checks = self.watch.unverified_checks(id);
        let encoding = encoding.map(str::to_owned);
        let buttons = MessageButtons::YesNo;
        let discard = MessageDialogResult::Yes;
        let prompt = if self.stale_disk_comparison(id) {
            self.tr(
                "当前对比已过期。建议先取消并重新比较。仍要丢弃所有未保存的修改，重新加载磁盘文件吗？",
                "The comparison is out of date. Cancel to compare again. Discard all unsaved edits and reload from disk anyway?",
            )
        } else {
            self.tr(
                "丢弃所有未保存的修改，重新加载磁盘文件？",
                "Discard all unsaved edits and reload from disk?",
            )
        };
        let dialog = AsyncMessageDialog::new()
            .set_parent(w)
            .set_title("Runepad")
            .set_level(MessageLevel::Warning)
            .set_buttons(buttons)
            .set_description(format!("{}\n{prompt}", tab.display_location()));
        self.await_discard(
            self.layout.active,
            discard.clone(),
            async move { dialog.show().await },
            w,
            cx,
            move |this, index, answer, w, cx| {
                let tab = &this.tabs[index];
                // A discard is specific to the draft the user was shown. The
                // watcher may also have established that the conflict is gone.
                if index != this.layout.active
                    || tab.doc.path != path
                    || !tab.dirty
                    || this.watch.conflicts.get(&id) != shown.as_ref()
                {
                    return;
                }
                if answer == discard && this.watch.unverified_checks(id) != checks {
                    return this.warn_stale_reload(cx);
                }
                if answer == discard && this.watch.reload_is_current(id, shown.as_ref()) {
                    this.read_again(index, true, encoding.as_deref(), w, cx);
                }
            },
        );
    }

    fn warn_stale_reload(&mut self, cx: &mut Cx) {
        self.warn(
            self.tr(
                "重载已停止，已保留当前草稿。请重新比较后再加载。",
                "Reload stopped. Draft kept. Compare again before reloading.",
            )
            .into(),
            cx,
        );
    }

    // A deferred tab can load before the first watch registration, even
    // without a saved fingerprint. Include its ID in both passes and check
    // its current state when the pass reaches it. Unopened references still
    // follow their own schedule, even if the watcher is unavailable.
    pub(super) fn probe_tabs(&self, when: Probe, w: &mut Window, cx: &mut Cx) {
        let deferred = matches!(when, Probe::Deferred);
        let ids: Vec<_> = self
            .tabs
            .iter()
            .filter(|t| {
                // A restored draft also has a gap between reading the old
                // fingerprint and attaching the directory listener.
                t.awaiting_restore()
                    || (!deferred && t.doc.fingerprint.is_some() && t.doc.path.is_some())
            })
            .map(|t| t.id)
            .collect();
        if ids.is_empty() {
            return;
        }
        let delay = cx.background_executor().timer(Duration::from_millis(350));
        cx.spawn_in(w, async move |weak, cx| {
            if let Probe::AfterRegistration(ready) = when {
                let _ = ready.recv().await;
            }
            delay.await;
            for id in ids {
                match weak.update_in(cx, |this, w, cx| {
                    let index = this.tabs.iter().position(|t| t.id == id)?;
                    if this.watch.reading(id) {
                        // The bytes may predate registration. Let the current
                        // request finish first, preserving any explicit decoder.
                        if !deferred {
                            this.watch.reads.recheck(id);
                        }
                        return None;
                    }
                    if this.tabs[index].awaiting_restore() != deferred
                        || (deferred && this.layout.active == index)
                    {
                        return None;
                    }
                    this.read_task(index, false, None, w, cx)
                }) {
                    Ok(Some(task)) => task.await,
                    Ok(None) => (),
                    Err(_) => break,
                }
            }
        })
        .detach();
    }

    pub(super) fn read_again(
        &mut self,
        index: usize,
        explicit: bool,
        encoding: Option<&str>,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        if let Some(task) = self.read_task(index, explicit, encoding, w, cx) {
            task.detach();
        }
    }

    fn read_task(
        &mut self,
        index: usize,
        explicit: bool,
        encoding: Option<&str>,
        w: &mut Window,
        cx: &mut Cx,
    ) -> Option<Task<()>> {
        let tab = &self.tabs[index];
        let path = tab.doc.path.clone()?;
        let pending = tab.awaiting_restore();
        let placeholder = tab.placeholder();
        let probe = pending && !explicit && index != self.layout.active;
        if !explicit && tab.dirty && tab.doc.fingerprint.is_none() {
            // v1 drafts have no byte-level comparison point. Neither a
            // watcher notification nor a rescan proves an external edit.
            self.watch.invalidate_unverified(tab.id);
            cx.notify();
            if tab.saving || self.watch.reading(tab.id) {
                self.watch.reads.recheck(tab.id);
            } else if index == self.layout.active {
                self.check_conflict(w, cx);
            }
            return None;
        }
        let (id, rev) = (tab.id, tab.revision);
        let request = self.watch.reads.begin(id, explicit, tab.saving)?;
        // A comparison is evidence for this discard only, never a baseline
        // for saving a legacy draft. Check the bytes even if a watch event
        // has not arrived yet.
        let legacy_checks = (explicit && tab.dirty && tab.doc.fingerprint.is_none())
            .then(|| self.watch.unverified_checks(id));
        // A conflict can change again after confirmation but before I/O
        // completes. Only discard for the disk version that was confirmed.
        let confirmed = if explicit {
            self.watch
                .conflicts
                .get(&id)
                .and_then(|c| c.fingerprint.clone())
                .or_else(|| self.compared_fingerprint(id).filter(|_| tab.dirty))
        } else {
            None
        };
        let old = tab.doc.clone();
        if explicit {
            self.tabs[index].pending_close = None;
        }
        let label = encoding.map(str::to_owned);
        let use_previous_decoder = !explicit || (confirmed.is_some() && label.is_none());
        let store = self.store.clone();
        let work = cx.background_spawn(async move {
            let reserved = store.is_internal(&path);
            let load = || {
                if reserved {
                    return Err("会话保留路径。Reserved session path.".into());
                }
                if !explicit && (probe || !placeholder) {
                    return storage::read_changed(&old);
                }
                // A conflict must decode the same way as its comparison pane.
                // A user-selected decoder still takes priority on explicit opens.
                let (doc, body) = if use_previous_decoder {
                    storage::restore_clean(&old)?
                } else {
                    storage::read_as(&path, label.as_deref())?
                };
                if !doc
                    .path
                    .as_deref()
                    .is_some_and(|p| same_reload_path(&path, p))
                {
                    return Err("The file path now points to a different location.".into());
                }
                Ok(Some((doc, body)))
            };
            // Match the editor's set_value argument before returning to the
            // foreground. An unchanged fingerprint still yields no body.
            let loaded =
                load().map(|change| change.map(|(doc, text)| (doc, SharedString::from(text))));
            loaded.map_err(|message| ReadFailure {
                message,
                over_open_limit: placeholder && !probe && files::exceeds_open_limit(&path),
                // A manual reload can beat the watcher. Preserve the only
                // readable copy unless this was just a decoder mismatch on
                // the exact original bytes.
                protect: !explicit
                    || (!placeholder
                        && old.fingerprint.is_some()
                        && (reserved || !matches!(storage::read_changed(&old), Ok(None)))),
            })
        });
        Some(cx.spawn_in(w, async move |weak, cx| {
            let result = work.await;
            // Search can start composing after a read-only tab requested its
            // body. Wait for commit instead of treating an empty editor as a
            // conflicting local edit. A newer request or close cancels this one.
            while placeholder
                && weak
                    .update(cx, |this, cx| {
                        this.watch.reads.current(id, request)
                            && this
                                .tabs
                                .get(this.layout.active)
                                .is_some_and(|tab| tab.id == id)
                            && this.composing(cx)
                    })
                    .unwrap_or(false)
            {
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
            }
            let _ = weak.update_in(cx, |this, w, cx| {
                let recheck = match this.watch.reads.finish(id, request) {
                    Completion::Obsolete => return,
                    Completion::Retry => {
                        if let Some(i) = this.tabs.iter().position(|t| t.id == id) {
                            this.read_again(i, false, None, w, cx);
                        }
                        return;
                    }
                    Completion::Apply { recheck } => recheck,
                };
                if recheck {
                    cx.defer_in(w, move |this, w, cx| {
                        if let Some(i) = this.tabs.iter().position(|t| t.id == id) {
                            this.read_again(i, false, None, w, cx);
                        }
                    });
                }
                let active = this
                    .tabs
                    .get(this.layout.active)
                    .is_some_and(|t| t.id == id);
                // Only a discard in the active tab depends on other inputs
                // in this view. A background placeholder has no local draft.
                let interrupted =
                    explicit && active && this.tabs[this.layout.active].dirty && this.composing(cx);
                let Some(tab) = this.tabs.iter_mut().find(|t| t.id == id && !t.saving) else {
                    return;
                };
                if pending
                    && (!tab.awaiting_restore()
                        || tab.revision != rev
                        || tab.dirty
                        || tab.editor.read(cx).is_composing())
                {
                    return;
                }
                // Activation may have joined an already running check. Its
                // changed bytes are ready to install directly. Otherwise
                // perform the requested full open, including encoding fallback.
                if probe && active && !matches!(result, Ok(Some(_))) {
                    return this.read_again(this.layout.active, false, None, w, cx);
                }
                let (doc, body) = match result {
                    Ok(Some(data)) => data,
                    Ok(None) => {
                        let recovered = this.watch.unavailable.remove(&id);
                        if this.watch.conflicts.remove(&id).is_some() || recovered {
                            cx.notify();
                        }
                        return;
                    }
                    Err(ReadFailure {
                        message: e,
                        over_open_limit,
                        protect,
                    }) => {
                        if legacy_checks.is_some() {
                            // No trusted baseline exists for an automatic
                            // recovery probe. A fresh comparison can retry.
                            this.watch.invalidate_unverified(id);
                        }
                        let name = tab.display_location();
                        if placeholder && !probe {
                            tab.doc.over_open_limit = over_open_limit;
                        }
                        if pending {
                            // A reference is not a local copy. Do not turn an
                            // empty editor into a draft if the disk is offline.
                            if probe {
                                return;
                            }
                            tab.pending_restore = None;
                            tab.doc.fingerprint = None;
                            this.watch.mark_unavailable(id);
                            this.schedule(cx);
                            return this.warn(
                                format!(
                                    "{name} · {} · {e}",
                                    this.tr(
                                        "文件暂不可用，已保留标签",
                                        "File unavailable, tab kept"
                                    )
                                ),
                                cx,
                            );
                        } else if protect {
                            if confirmed.is_none() {
                                this.watch.conflicts.remove(&id);
                            }
                            this.watch.unavailable.insert(id);
                            // A vanished file's open buffer may now be the only
                            // remaining copy. Keep it in the next checkpoint.
                            if tab.doc.fingerprint.is_some() && tab.retain_as_draft() {
                                this.schedule(cx);
                                this.sync_title(w);
                            }
                        }
                        return this.warn(
                            format!(
                                "{name} · {} · {e}",
                                this.tr("读取失败，已保留当前内容", "Read failed, contents kept")
                            ),
                            cx,
                        );
                    }
                };
                let editor = tab.editor.read(cx);
                let changed = tab.revision != rev
                    || interrupted
                    || editor.is_composing()
                    || tab.search.as_ref().is_some_and(|p| p.composing(cx))
                    || (confirmed.is_some() && confirmed != doc.fingerprint);
                if let Some(checks) = legacy_checks
                    && (checks != this.watch.unverified_checks(id) || changed)
                {
                    // The interrupted read must not pin these bytes as a
                    // conflict. Legacy drafts cannot refresh it automatically.
                    this.watch.invalidate_unverified(id);
                    return this.warn_stale_reload(cx);
                }
                let was_unavailable = this.watch.unavailable.remove(&id);
                let emptied = body.is_empty() && editor.text().len() > 0;
                let same_bytes = tab.doc.fingerprint == doc.fingerprint;
                match decide(
                    !pending && same_bytes,
                    changed,
                    tab.dirty,
                    explicit,
                    emptied,
                ) {
                    Action::Ignore => return,
                    Action::Conflict => {
                        this.watch.record_conflict(id, doc.fingerprint);
                        if tab.retain_as_draft() {
                            this.schedule(cx);
                            this.sync_title(w);
                        }
                        this.check_conflict(w, cx);
                        cx.notify();
                        return;
                    }
                    Action::Reload => (),
                }
                this.watch.conflicts.remove(&id);
                if explicit {
                    // Remounts may leave the previous OS handle silently
                    // attached to the old directory, even at the same path.
                    let mut rearm = HashSet::new();
                    if was_unavailable
                        && let Some(parent) = doc.path.as_deref().and_then(Path::parent)
                    {
                        rearm.insert(parent.to_owned());
                    }
                    this.watch.register(rearm);
                }
                let lang = tab.tools.language(&doc, None, body.len());
                let saved = tab
                    .pending_restore
                    .take()
                    .filter(|_| same_bytes && tab.doc.encoding == doc.encoding);
                tab.editor.update(cx, |s, cx| {
                    let pos = if pending {
                        let (line, col) = saved.as_ref().map_or((0, 0), |v| v.position);
                        Position::new(line, col)
                    } else {
                        s.cursor_position()
                    };
                    let offset = s.scroll_offset();
                    if s.language_name().as_ref() != lang {
                        desk::apply_language(s, lang, w, cx);
                    }
                    s.set_value(body, w, cx);
                    // set_cursor_position also steals focus from the current
                    // editor or find field when a background read finishes.
                    let at = s.text().position_to_offset(&pos);
                    s.set_selected_range(at..at, cx);
                    s.set_scroll_offset(offset, cx);
                });
                if let Some(view) = saved.and_then(|v| v.view) {
                    tab.restore_view(view, cx);
                }
                tab.baseline = Some(tab.editor.read(cx).text().clone());
                tab.doc = doc;
                tab.dirty = false;
                tab.prune_bookmarks(cx);
                tab.revision += 1;
                let name = tab.name();
                this.refresh_text_stats(id, w, cx);
                if active {
                    if pending {
                        this.prewrap_active(w, cx);
                        this.check_conflict(w, cx);
                    }
                    this.refresh_preview(cx);
                    this.finish_explore_jump(cx);
                }
                this.sync_title(w);
                this.schedule(cx);
                if pending {
                    cx.notify();
                } else {
                    this.warn(
                        format!("{name} · {}", this.tr("已重新加载", "Reloaded")),
                        cx,
                    );
                }
            });
        }))
    }
}

#[cfg(all(test, feature = "ui-tests"))]
mod ui_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[cfg(windows)]
    #[test]
    fn watch_event_matches_canonical_unc_path() {
        let mut changes = Changes::default();
        changes.add(Event::Disk(
            notify::Event::new(EventKind::Create(notify::event::CreateKind::File))
                .add_path(PathBuf::from(r"\\SERVER\share\Notes.txt")),
        ));
        assert!(changes.matches(Path::new(r"\\?\UNC\server\share\notes.txt")));
        assert!(!changes.matches(Path::new(r"\\?\UNC\server\other\notes.txt")));
        assert!(changes.listing_changed(Path::new(r"\\?\UNC\server\share\")));
        assert!(changes.replaced(Path::new(r"\\?\UNC\server\share\notes.txt")));
    }

    #[cfg(windows)]
    #[test]
    fn reload_only_accepts_the_same_windows_path_with_or_without_the_extended_prefix() {
        let local = Path::new(r"D:\notes\文.txt");
        let share = Path::new(r"\\server\share\文.txt");
        assert!(same_reload_path(local, Path::new(r"\\?\D:\notes\文.txt")));
        assert!(same_reload_path(
            share,
            Path::new(r"\\?\UNC\server\share\文.txt")
        ));
        assert!(!same_reload_path(local, Path::new(r"\\?\C:\notes\文.txt")));
        assert!(!same_reload_path(local, Path::new(r"\\?\D:\NOTES\文.txt")));
        assert!(!same_reload_path(
            share,
            Path::new(r"\\?\UNC\server\other\文.txt")
        ));
        assert!(!same_reload_path(Path::new(r"D:\notes\x\..\文.txt"), local));
    }

    #[test]
    fn read_order_protects_unsaved_changes_and_ime() {
        assert_eq!(decide(true, true, true, false, false), Action::Ignore);
        assert_eq!(decide(false, true, false, false, false), Action::Conflict);
        assert_eq!(decide(false, false, true, false, false), Action::Conflict);
        assert_eq!(decide(false, false, false, false, false), Action::Reload);
        assert_eq!(decide(false, false, true, true, false), Action::Reload);
        assert_eq!(decide(true, true, true, true, false), Action::Conflict);
    }

    #[test]
    fn automatic_truncation_protects_even_a_clean_buffer() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("document.txt");
        std::fs::write(&path, "唯一副本").unwrap();
        let (old, text) = storage::read(&path).unwrap();
        std::fs::write(&path, "").unwrap();
        let (doc, body) = storage::read_changed(&old).unwrap().unwrap();
        let same = old.fingerprint == doc.fingerprint;
        let emptied = body.is_empty() && !text.is_empty();
        assert_eq!(decide(same, false, false, false, emptied), Action::Conflict);
        assert_eq!(decide(same, false, true, true, emptied), Action::Reload);
        assert_eq!(decide(same, true, true, true, emptied), Action::Conflict);
    }

    #[test]
    fn rename_event_tracks_both_paths_and_parents() {
        let mut changes = Changes::default();
        let event = notify::Event::new(EventKind::Modify(notify::event::ModifyKind::Name(
            notify::event::RenameMode::Both,
        )))
        .add_path("a/old".into())
        .add_path("b/new".into());
        changes.add(Event::Disk(event));
        assert!(changes.matches(Path::new("a/old")));
        assert!(changes.matches(Path::new("b/new")));
        assert!(!changes.matches(Path::new("b/other")));
        assert!(changes.folders.contains(Path::new("a")));
        assert!(changes.folders.contains(Path::new("b")));
        assert!(changes.replaced(Path::new("a/old")));
        assert!(changes.replaced(Path::new("b/new")));
        assert!(!changes.replaced(Path::new("b")));
        for subtree in ["a/old/notes", "b/new/notes"] {
            let dir = Path::new(subtree);
            assert!(changes.replaced(dir));
            assert!(changes.listing_changed(dir));
            assert!(changes.matches(&dir.join("file.txt")));
        }
        assert!(!changes.replaced(Path::new("b/newest/notes")));
        assert!(!changes.listing_changed(Path::new("a/older")));
        assert!(!changes.matches(Path::new("a/older/file.txt")));
    }

    #[test]
    fn content_writes_skip_directory_listings_and_siblings() {
        let mut changes = Changes::default();
        let event = notify::Event::new(EventKind::Modify(notify::event::ModifyKind::Data(
            notify::event::DataChange::Content,
        )))
        .add_path("a/b/file.txt".into());
        changes.add(Event::Disk(event));
        assert!(changes.matches(Path::new("a/b/file.txt")));
        assert!(!changes.matches(Path::new("a/file.txt")));
        assert!(!changes.listing_changed(Path::new("a/b")));
        assert!(!changes.listing_changed(Path::new("a")));
        assert!(changes.replaced.is_empty());
    }

    #[test]
    fn stale_discard_does_not_supersede_newer_disk_checks() {
        let mut monitor = Monitor::default();
        let first = Conflict {
            fingerprint: Some("first".to_owned()),
            kept: false,
        };
        assert!(monitor.reload_is_current(7, None));
        monitor.conflicts.insert(7, first.clone());
        assert!(!monitor.reload_is_current(7, None));
        assert!(monitor.reload_is_current(7, Some(&first)));
        let request = monitor.reads.begin(7, false, false).unwrap();
        assert!(!monitor.reload_is_current(7, Some(&first)));
        monitor.reads.finish(7, request);
        monitor.record_conflict(7, Some("second".to_owned()));
        assert!(!monitor.reload_is_current(7, Some(&first)));
        monitor.forget(7);
        assert!(!monitor.reload_is_current(7, Some(&first)));
    }

    #[test]
    fn keep_only_acknowledges_one_disk_version_until_reopen() {
        let mut monitor = Monitor::default();
        monitor.record_conflict(1, Some("b".into()));
        monitor.conflicts.get_mut(&1).unwrap().kept = true;
        monitor.record_conflict(1, Some("b".into()));
        assert!(monitor.conflicts[&1].kept);
        monitor.record_conflict(1, Some("c".into()));
        assert!(!monitor.conflicts[&1].kept);
        monitor.conflicts.get_mut(&1).unwrap().kept = true;
        monitor.reopen(1);
        monitor.record_conflict(1, Some("c".into()));
        assert!(!monitor.conflicts[&1].kept);
    }

    #[test]
    fn saves_invalidate_old_reads_and_require_one_recheck() {
        let mut monitor = Monitor::default();
        monitor.reads.begin(7, false, false).unwrap();
        monitor.cancel_read(7);
        assert!(!monitor.reading(7));
        assert!(monitor.take_recheck(7));
        assert!(!monitor.take_recheck(7));
    }

    #[test]
    fn merging_registration_keeps_runtime_checks_without_repeating_startup() {
        let temp = tempfile::tempdir().unwrap();
        let startup = temp.path().canonicalize().unwrap();
        let added = startup.join("added");
        let removed = startup.join("removed");
        std::fs::create_dir(&added).unwrap();
        let (tx, plans) = async_channel::unbounded();
        let mut monitor = Monitor {
            registrations: Some(tx),
            ..Default::default()
        };
        monitor.subscribe(HashSet::from([startup.clone()]), true);
        monitor.subscribe(
            HashSet::from([startup.clone(), added.clone(), removed.clone()]),
            false,
        );
        monitor.subscribe(HashSet::from([startup.clone(), added.clone()]), false);
        let mut plan = plans.try_recv().unwrap();
        while let Ok(newer) = plans.try_recv() {
            plan.merge(newer);
        }
        let (tx, events) = async_channel::unbounded();
        let mut watches = Watches::default();
        watches.update(&mut notify::NullWatcher, plan, &|event| {
            tx.try_send(event).unwrap()
        });
        let mut changes = Changes::default();
        changes.add(events.try_recv().unwrap());
        assert!(events.is_empty());
        assert!(changes.matches(&added.join("new.txt")));
        assert!(!changes.matches(&startup.join("original.txt")));
        assert!(!changes.matches(&removed.join("closed.txt")));
        assert!(!changes.listing_changed(&added));
        assert!(!changes.replaced(&added));
    }

    fn system_watcher() -> (
        notify::RecommendedWatcher,
        std::sync::mpsc::Receiver<notify::Event>,
    ) {
        let (tx, rx) = std::sync::mpsc::channel();
        let watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
            if let Ok(event) = event {
                let _ = tx.send(event);
            }
        })
        .unwrap();
        (watcher, rx)
    }

    fn observe(rx: &std::sync::mpsc::Receiver<notify::Event>, check: impl Fn(&Changes) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut changes = Changes::default();
        while !check(&changes) {
            let event = rx
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .expect("no matching filesystem notification");
            if !matches!(event.kind, EventKind::Access(_)) {
                changes.add(Event::Disk(event));
            }
        }
    }

    #[test]
    fn parent_watch_observes_atomic_replacement() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let file = root.join("中文 test.txt");
        std::fs::write(&file, b"before").unwrap();
        let (mut watcher, rx) = system_watcher();
        watcher.watch(&root, RecursiveMode::NonRecursive).unwrap();
        storage::atomic_write(&file, b"after").unwrap();
        observe(&rx, |changes| {
            changes.paths.contains(event_key(&file).as_ref())
        });
        assert_eq!(storage::read(&file).unwrap().1, "after");
    }

    #[test]
    fn missing_tab_parent_keeps_a_real_ancestor_watch_after_root_removal() {
        let dir = tempfile::tempdir().unwrap();
        let parent = dir.path().canonicalize().unwrap();
        let root = parent.join("project");
        let nested = root.join("notes");
        let file = nested.join("file.txt");
        let (mut watcher, rx) = system_watcher();
        let mut watches = Watches::default();
        let (tx, events) = async_channel::unbounded();
        let tabs = HashSet::from([nested.clone()]);
        let mut update = |watches: &mut Watches, dirs, rearm| {
            watches.update(
                &mut watcher,
                Registration {
                    dirs,
                    rearm,
                    added: HashSet::new(),
                },
                &|e| tx.try_send(e).unwrap(),
            );
        };
        // An unavailable tree root initially provides the parent watch.
        update(
            &mut watches,
            HashSet::from([parent.clone(), nested.clone()]),
            HashSet::new(),
        );
        update(&mut watches, tabs.clone(), HashSet::new());
        assert_eq!(watches.active, HashSet::from([parent]));
        assert!(events.is_empty());

        // Recreate each level separately. Non-recursive watches must move
        // down one level on each event and release the old ancestor.
        for path in [&root, &nested] {
            std::fs::create_dir(path).unwrap();
            observe(&rx, |changes| {
                changes.replaced.contains(event_key(path).as_ref()) && changes.replaced(&nested)
            });
            update(&mut watches, tabs.clone(), tabs.clone());
            assert_eq!(watches.active, HashSet::from([path.clone()]));
        }
        let mut changes = Changes::default();
        changes.add(events.try_recv().unwrap());
        assert!(changes.matches(&file));
        assert!(changes.listing_changed(&nested));
        assert!(!changes.replaced(&nested));
        assert!(events.is_empty());
        std::fs::write(&file, b"after").unwrap();
        observe(&rx, |changes| {
            changes.paths.contains(event_key(&file).as_ref())
        });
        update(&mut watches, HashSet::new(), HashSet::new());
        assert!(watches.active.is_empty());
        assert!(watches.missing.is_empty());
    }

    #[test]
    fn retrying_unchanged_requests_only_promotes_missing_directories_once() {
        let dir = tempfile::tempdir().unwrap();
        let parent = dir.path().canonicalize().unwrap();
        let root = parent.join("project");
        std::fs::write(&root, b"not a directory").unwrap();
        let (mut watcher, _) = system_watcher();
        let (tx, events) = async_channel::unbounded();
        let mut watches = Watches::default();
        let mut retry = |watches: &mut Watches| {
            watches.update(
                &mut watcher,
                Registration {
                    dirs: HashSet::from([root.clone()]),
                    added: HashSet::new(),
                    rearm: HashSet::new(),
                },
                &|e| tx.try_send(e).unwrap(),
            );
        };
        retry(&mut watches);
        retry(&mut watches);
        assert_eq!(watches.active, HashSet::from([parent]));
        assert!(events.is_empty());
        std::fs::remove_file(&root).unwrap();
        std::fs::create_dir(&root).unwrap();
        retry(&mut watches);
        retry(&mut watches);
        assert_eq!(watches.active, HashSet::from([root.clone()]));
        assert!(matches!(events.try_recv(), Ok(Event::Recovered(p)) if p == root));
        assert!(events.is_empty());
    }
}
