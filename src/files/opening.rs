//! Resolve directory aliases, hard links and protected session files on a
//! worker. The foreground only compares the path spellings in the snapshot.
use super::*;

// EditorState construction needs a Window. Bound both cheap and expensive
// batches, yielding to platform input between foreground turns.
const EDITORS_PER_TURN: usize = 8;
const TURN_BUDGET: Duration = Duration::from_millis(4);

pub(super) enum Placement {
    Internal,
    Existing(PathBuf),
    New,
}

pub(super) struct CheckedOpen {
    pub(super) entry: Opened,
    pub(super) placement: Placement,
}

impl CheckedOpen {
    fn builds_editor(&self) -> bool {
        matches!(self.placement, Placement::New)
            && self
                .entry
                .result
                .as_ref()
                .is_ok_and(|t| t.doc.path.is_some())
    }

    pub(super) fn prepare(batch: Vec<Opened>, existing: &[PathBuf], store: &Store) -> Vec<Self> {
        let mut added = Vec::new();
        batch
            .into_iter()
            .map(|entry| {
                let doc = entry.result.as_ref().ok().and_then(|t| t.doc.path.as_ref());
                let path = doc.unwrap_or(&entry.path);
                // Atomic replacement affects one name. Distinct hard links must
                // remain distinct tabs, even if their current bytes are identical.
                let placement = if doc.is_some() && store.is_internal(path) {
                    Placement::Internal
                } else if let Some(p) = existing
                    .iter()
                    .chain(&added)
                    .find(|p| storage::same_entry(p, path))
                {
                    Placement::Existing(p.clone())
                } else {
                    if let Some(p) = doc {
                        added.push(p.clone());
                    }
                    Placement::New
                };
                Self { entry, placement }
            })
            .collect()
    }
}

enum Intent {
    Files,
    Navigate(Navigation),
    Recent,
    Reopen,
    Encoding(String),
}

struct Request {
    paths: Vec<PathBuf>,
    reserved: Vec<PathBuf>,
    intent: Intent,
}

impl Request {
    fn single(path: PathBuf, intent: Intent) -> Self {
        Self {
            paths: vec![path],
            reserved: Vec::new(),
            intent,
        }
    }

    fn superseded(&self, s: &mut Workspace, w: &Window, cx: &App) -> bool {
        let Intent::Navigate(n) = &self.intent else {
            return false;
        };
        if n.current(s, w, cx) {
            return false;
        }
        // Only the pending file open owns a jump, and a newer request
        // may already have installed its own target.
        if n.generation == s.explore.location_request {
            s.cancel_location_request();
        }
        true
    }

    fn reserve(&mut self, s: &Workspace) -> bool {
        if let Some(path) = &s.pending_save
            && !self.reserved.contains(path)
        {
            self.reserved.push(path.clone());
            return true;
        }
        false
    }

    fn read(&self) -> Vec<Opened> {
        if let Intent::Encoding(label) = &self.intent {
            let path = self.paths[0].clone();
            let result = storage::read_as(&path, Some(label)).map(|(doc, text)| Loaded {
                doc,
                text: text.into(),
                dirty: false,
                pos: None,
                unavailable: None,
            });
            return vec![Opened::new(path, result).exclude(&self.reserved)];
        }
        Opened::batch(self.paths.clone(), &self.reserved)
    }
}

// Only the foreground owns these entities. Keep each moved body paired with
// its checked placement. Retries must never reuse a drained Loaded::text.
pub(super) struct ReadyOpen {
    pub(super) checked: CheckedOpen,
    pub(super) tab: Option<Box<Tab>>,
}

impl ReadyOpen {
    pub(super) fn new(checked: CheckedOpen) -> Self {
        Self { checked, tab: None }
    }

    fn prepare(&mut self, s: &mut Workspace, w: &mut Window, cx: &mut Cx) -> usize {
        if self.checked.builds_editor()
            && let Ok(file) = &mut self.checked.entry.result
        {
            let text = std::mem::take(&mut file.text);
            let bytes = text.len();
            self.tab = Some(Box::new(s.build_tab(
                file.doc.clone(),
                text,
                false,
                None,
                w,
                cx,
            )));
            return bytes;
        }
        0
    }
}

struct Staging {
    // Dropping the sender releases the next batch, even on cancellation.
    _done: async_channel::Sender<()>,
    request: Request,
    epoch: u64,
    existing: Vec<PathBuf>,
    opening: watch::Opening,
    options: (bool, bool, bool, usize),
    rows: Vec<ReadyOpen>,
    next: usize,
}

impl Staging {
    // Hidden tabs miss live preference updates until they are installed.
    fn options(s: &Workspace) -> (bool, bool, bool, usize) {
        (
            s.layout.whitespace,
            s.layout.wrap,
            s.layout.line_numbers.unwrap_or(true),
            s.layout.tab_size.unwrap_or(4),
        )
    }

    fn advance(mut self, s: &mut Workspace, w: &mut Window, cx: &mut Cx) {
        if self.next != 0 {
            if self.request.superseded(s, w, cx) {
                return;
            }
            if self.request.reserve(s)
                || self.epoch != s.file_epoch
                || s.file_ui_busy(w, cx)
                || self.options != Self::options(s)
                || !s.file_paths().eq(&self.existing)
            {
                // Drop all hidden editors and the watch ticket before waiting.
                // A fresh read starts its own ticket and rechecks every alias.
                let request = self.request;
                return s
                    .when_ui_ready(w, cx, move |s, w, cx| s.dispatch_open(request, None, w, cx));
            }
        }

        let start = Instant::now();
        let end = (self.next + EDITORS_PER_TURN).min(self.rows.len());
        while self.next < end {
            let bytes = self.rows[self.next].prepare(s, w, cx);
            self.next += 1;
            if bytes >= LARGE || start.elapsed() >= TURN_BUDGET {
                break;
            }
        }
        if self.next == self.rows.len() {
            // Publish once, in request order. Focus, MRU, watcher matching
            // and removal of an untouched scratch all depend on current UI.
            return s.accept_ready(self.rows.into_iter(), Some(self.opening), None, w, cx);
        }
        cx.spawn_in(w, async move |weak, cx| {
            // A deferred callback can run in the same event-loop turn.
            cx.background_executor()
                .timer(Duration::from_millis(1))
                .await;
            let _ = weak.update_in(cx, |s, w, cx| self.advance(s, w, cx));
        })
        .detach();
    }
}

impl Workspace {
    pub(super) fn reopen_tab(&mut self, index: usize, w: &mut Window, cx: &mut Cx) {
        // A slow close check must not remove the tab we just reopened.
        let tab = &mut self.tabs[index];
        tab.pending_close = None;
        self.watch.reopen(tab.id);
        if !tab.awaiting_restore() {
            self.read_again(index, false, None, w, cx);
        }
    }

    pub(crate) fn open_recent(&mut self, path: PathBuf, w: &mut Window, cx: &mut Cx) {
        if self.loading || self.native_dialog || self.composing(cx) {
            return;
        }
        if let Some(index) = self.open_tab(&path) {
            self.reopen_tab(index, w, cx);
            self.activate(index, w, cx);
            return;
        }
        self.dispatch_open(Request::single(path, Intent::Recent), None, w, cx);
    }

    pub(crate) fn open_closed_path(&mut self, path: PathBuf, w: &mut Window, cx: &mut Cx) {
        self.dispatch_open(Request::single(path, Intent::Reopen), None, w, cx);
    }

    pub(super) fn open_as(&mut self, path: PathBuf, encoding: String, w: &mut Window, cx: &mut Cx) {
        self.dispatch_open(
            Request::single(path, Intent::Encoding(encoding)),
            None,
            w,
            cx,
        );
    }

    pub(crate) fn open(&mut self, paths: Vec<PathBuf>, w: &mut Window, cx: &mut Cx) {
        // A second launch can request only activation, with no paths to read.
        if paths.is_empty() {
            return self.interrupt_exit_for_open(cx);
        }
        self.open_requested(paths, Vec::new(), w, cx);
    }

    pub(crate) fn open_requested(
        &mut self,
        paths: Vec<PathBuf>,
        reserved: Vec<PathBuf>,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        self.open_batch(paths, reserved, None, w, cx);
    }

    pub(crate) fn open_batch(
        &mut self,
        paths: Vec<PathBuf>,
        reserved: Vec<PathBuf>,
        navigation: Option<Navigation>,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        let intent = navigation.map_or(Intent::Files, Intent::Navigate);
        self.dispatch_open(
            Request {
                paths,
                reserved,
                intent,
            },
            None,
            w,
            cx,
        );
    }

    fn file_paths(&self) -> impl Iterator<Item = &PathBuf> {
        self.tabs.iter().filter_map(|t| t.doc.path.as_ref())
    }

    fn dispatch_open(
        &mut self,
        mut request: Request,
        previous: Option<(Vec<CheckedOpen>, watch::Opening)>,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        if request.paths.is_empty() || self.loading || request.superseded(self, w, cx) {
            return;
        }
        self.interrupt_exit_for_open(cx);
        request.reserve(self);
        if self.file_action {
            return self
                .when_ui_ready(w, cx, move |s, w, cx| s.dispatch_open(request, None, w, cx));
        }
        let epoch = self.file_epoch;
        let existing: Vec<_> = self.file_paths().cloned().collect();
        let store = self.store.clone();
        let (entries, opening) = match previous {
            Some((entries, opening)) => (Some(entries), opening),
            None => (None, self.watch.begin_open()),
        };
        let work = cx.background_spawn(async move {
            let batch = match entries {
                Some(entries) => entries
                    .into_iter()
                    .map(|checked| checked.entry.exclude(&request.reserved))
                    .collect(),
                None => request.read(),
            };
            let checked = CheckedOpen::prepare(batch, &existing, &store);
            (request, existing, checked)
        });
        cx.spawn_in(w, async move |weak, cx| {
            let (mut request, existing, checked) = work.await;
            let checked_reservations = request.reserved.len();
            // Queue only the foreground construction of multi-editor batches.
            // Disk reads and single-file opens can still finish independently.
            // Revalidate paths and reservations *after* waiting for the slot.
            let slot = if checked
                .iter()
                .filter(|e| e.builds_editor())
                .nth(1)
                .is_some()
            {
                let (done, waiting) = async_channel::bounded(1);
                let Ok(previous) = weak.update(cx, |s, _| {
                    request.reserve(s);
                    s.building_tabs.replace(waiting)
                }) else {
                    return;
                };
                if let Some(previous) = previous
                    && !previous.is_closed()
                {
                    let _ = previous.recv().await;
                    cx.background_executor()
                        .timer(Duration::from_millis(1))
                        .await;
                }
                Some(done)
            } else {
                None
            };
            let _ = weak.update_in(cx, |s, w, cx| {
                if request.superseded(s, w, cx) {
                    return;
                }
                // Keep every reservation encountered across drop classification,
                // reads and retries, including one acquired during this read.
                let new_save = request.reserve(s) || request.reserved.len() != checked_reservations;
                if epoch != s.file_epoch || s.file_ui_busy(w, cx) {
                    return s.when_ui_ready(w, cx, move |s, w, cx| {
                        s.dispatch_open(request, None, w, cx)
                    });
                }
                if new_save || !s.file_paths().eq(&existing) {
                    // Keep the bytes and watch ticket across a tab-only change.
                    return s.dispatch_open(request, Some((checked, opening)), w, cx);
                }
                match request.intent {
                    Intent::Navigate(_)
                        if checked.iter().all(|item| item.entry.result.is_err()) =>
                    {
                        s.cancel_location_request();
                    }
                    Intent::Reopen if matches!(checked[0].placement, Placement::Existing(_)) => {
                        return s.reopen_closed(w, cx);
                    }
                    Intent::Recent | Intent::Reopen
                        if matches!(checked[0].entry.result, Err(OpenIssue::Read(_)))
                            && matches!(checked[0].placement, Placement::New) =>
                    {
                        s.layout.recent.retain(|p| p != &request.paths[0]);
                        menus::native(&s.layout, cx);
                        s.schedule(cx);
                    }
                    _ => {}
                }
                let Some(done) = slot else {
                    return s.accept_files(checked, Some(opening), w, cx);
                };
                Staging {
                    _done: done,
                    request,
                    epoch,
                    existing,
                    opening,
                    options: Staging::options(s),
                    rows: checked.into_iter().map(ReadyOpen::new).collect(),
                    next: 0,
                }
                .advance(s, w, cx);
            });
        })
        .detach();
    }
}
