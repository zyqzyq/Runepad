//! Resolve directory aliases, hard links and protected session files on a
//! worker. The foreground only compares the path spellings in the snapshot.
use super::*;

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
    Navigate(u64),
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

    fn superseded(&self, s: &Workspace) -> bool {
        matches!(self.intent, Intent::Navigate(n) if n != s.explore.location_request)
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
                text,
                dirty: false,
                pos: None,
                unavailable: None,
            });
            return vec![Opened::new(path, result).exclude(&self.reserved)];
        }
        Opened::batch(self.paths.clone(), &self.reserved)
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
        navigation: Option<u64>,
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
        if request.paths.is_empty() || self.loading || request.superseded(self) {
            return;
        }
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
            let _ = weak.update_in(cx, |s, w, cx| {
                if request.superseded(s) {
                    return;
                }
                // Keep every reservation encountered across drop classification,
                // reads and retries, including one acquired during this read.
                let new_save = request.reserve(s);
                if epoch != s.file_epoch || s.file_action || s.native_dialog || s.composing(cx) {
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
                s.accept_files(checked, Some(opening), w, cx);
            });
        })
        .detach();
    }
}
