//! Snapshotting is a UI operation. Encoding, checking files and committing
//! generations belong to the worker. A cancelled timer never owns a writer.
use super::*;

#[derive(Default)]
pub(super) struct Checkpoints {
    generation: u64,
    due: Option<Instant>,
    pending: Option<Task<()>>,
    // A worker owns the only sender. Dropping its foreground waiter cannot
    // release the next snapshot early, even if the worker has already started.
    writing: Option<async_channel::Receiver<()>>,
    closing: bool,
}

impl Checkpoints {
    fn supersede(&mut self) -> u64 {
        self.pending = None;
        self.generation += 1;
        self.generation
    }

    fn deadline(&mut self, now: Instant) -> Duration {
        let due = *self.due.get_or_insert(now + Duration::from_secs(5));
        due.saturating_duration_since(now)
            .min(Duration::from_millis(650))
    }
}

impl Workspace {
    pub(super) fn snapshot(&self, cx: &App) -> Snapshot<Rope> {
        let mut layout = self.layout.clone();
        layout.tab_tools = self
            .tabs
            .iter()
            .enumerate()
            .filter_map(|(i, t)| t.tools.snapshot().map(|m| (i, m)))
            .collect();
        layout.scratch = self
            .tabs
            .iter()
            .enumerate()
            .filter_map(|(i, t)| t.scratch.clone().map(|meta| (i, meta)))
            .collect();
        layout.views = self
            .tabs
            .iter()
            .map(|t| {
                if let Some(deferred) = &t.pending_restore {
                    return deferred.view.clone().unwrap_or_else(|| session::ViewState {
                        selections: Vec::new(),
                        scroll: (0., 0.),
                    });
                }
                let e = t.editor.read(cx);
                session::ViewState {
                    selections: e.selections(),
                    scroll: (f32::from(e.scroll_offset().x), e.scroll_y_f64()),
                }
            })
            .collect();
        Snapshot {
            version: 1,
            layout,
            tabs: self.tabs.iter().map(|t| t.saved(cx)).collect(),
        }
    }

    pub(super) fn checkpoint_on_hide(&mut self, cx: &mut Cx) {
        if self.checkpoints.due.is_some() {
            self.checkpoints.due = Some(Instant::now());
            self.schedule(cx);
        }
    }

    // A forwarded request has already been acknowledged. Invalidate an older
    // exit before yielding to file I/O, even if none of its tabs exist yet.
    pub(super) fn interrupt_exit_for_open(&mut self, cx: &mut Cx) {
        if self.checkpoints.closing {
            self.schedule(cx);
        }
    }

    fn write_snapshot(&mut self, cx: &mut Cx) -> Task<Result<(), String>> {
        let snapshot = self.snapshot(cx);
        let store = self.store.clone();
        let generation = self.checkpoints.generation;
        let (done, writing) = async_channel::bounded(1);
        self.checkpoints.writing = Some(writing);
        cx.background_spawn(async move {
            let _done = done;
            store.commit(generation, snapshot)
        })
    }

    pub(super) fn schedule(&mut self, cx: &mut Cx) {
        if self.loading {
            return;
        }
        let generation = self.checkpoints.supersede();
        let delay = cx
            .background_executor()
            .timer(self.checkpoints.deadline(Instant::now()));
        let previous = self.checkpoints.writing.clone();
        self.checkpoints.pending = Some(cx.spawn(async move |weak, cx| {
            delay.await;
            // Keep only the latest pending request, without capturing another
            // set of ropes while the previous generation is still being written.
            if let Some(previous) = previous {
                let _ = previous.recv().await;
            }
            for pause in [0, 3, 10, 30] {
                if pause != 0 {
                    cx.background_executor()
                        .timer(Duration::from_secs(pause))
                        .await;
                }
                let work = loop {
                    match weak.update(cx, |s, cx| {
                        if s.checkpoints.generation != generation {
                            return None;
                        }
                        if s.tabs_composing(cx) {
                            return Some(None);
                        }
                        s.checkpoints.due = None;
                        Some(Some(s.write_snapshot(cx)))
                    }) {
                        Ok(Some(Some(work))) => break work,
                        Ok(Some(None)) => {
                            cx.background_executor()
                                .timer(Duration::from_millis(350))
                                .await
                        }
                        _ => return,
                    }
                };
                let result = work.await;
                let retry = weak.update(cx, |s, cx| {
                    if s.checkpoints.generation != generation {
                        return false;
                    }
                    let failed = result.is_err();
                    s.checkpoint_result(result, cx);
                    failed
                });
                if !matches!(retry, Ok(true)) {
                    break;
                }
            }
        }));
    }

    fn checkpoint_result(&mut self, result: Result<(), String>, cx: &mut Cx) {
        let error = result.err().map(|reason| format!(
            "{}\n{reason}", self.tr(
                "恢复文件未写入，退出前请另存草稿或排除故障后重试。",
                "Recovery file not saved. Save drafts separately or fix the problem and retry before closing."
            )
        ));
        if self.checkpoint_error != error {
            self.checkpoint_error = error;
            cx.notify();
        }
    }

    fn can_exit(&mut self, cx: &mut Cx) -> bool {
        if self.file_action
            || self.native_dialog
            || self.tabs.iter().any(|t| t.saving)
            || self.composing(cx)
        {
            self.warn(
                self.tr(
                    "请先关闭对话框、等待保存完成或确认输入法候选。",
                    "Close any dialog and finish saving or composing text first.",
                )
                .into(),
                cx,
            );
            return false;
        }
        true
    }

    fn begin_exit(&mut self) -> u64 {
        // Exit preserves every remaining tab and checks their disk copies
        // itself. An earlier close probe must not remove one mid-snapshot.
        for tab in &mut self.tabs {
            tab.pending_close = None;
        }
        self.checkpoints.closing = true;
        self.checkpoints.due = None;
        self.checkpoints.supersede()
    }

    // Never replay a close across an edit, a new dialog, or IME composition.
    fn exit_is_current(&mut self, generation: u64, cx: &mut Cx) -> bool {
        if self.checkpoints.generation != generation {
            self.checkpoints.closing = false;
            self.warn(
                self.tr(
                    "退出期间工作区已更改，窗口已保留。",
                    "The workspace changed while closing. The window was kept open.",
                )
                .into(),
                cx,
            );
            return false;
        }
        if !self.can_exit(cx) {
            self.checkpoints.closing = false;
            self.schedule(cx);
            return false;
        }
        true
    }

    fn finish_exit(&mut self, result: Result<(), String>, cx: &mut Cx) -> bool {
        self.checkpoints.closing = false;
        let saved = result.is_ok();
        self.checkpoint_result(result, cx);
        if !saved {
            self.schedule(cx);
        }
        saved
    }

    // Native close, the title bar and Quit share this path. Only startup can
    // close immediately: until it finishes the previous session is authoritative.
    pub(super) fn request_exit(&mut self, w: &mut Window, cx: &mut Cx) -> bool {
        if self.loading {
            return true;
        }
        if self.checkpoints.closing || !self.can_exit(cx) {
            return false;
        }
        self.record_bounds(w, cx);
        let generation = self.begin_exit();
        let previous = self.checkpoints.writing.clone();
        let checks = self
            .tabs
            .iter()
            .filter_map(|tab| {
                let (path, nonempty) = tab.disk_check(cx)?;
                Some((tab.id, tab.revision, path.to_owned(), nonempty))
            })
            .collect::<Vec<_>>();
        cx.spawn_in(w, async move |weak, cx| {
            if let Some(previous) = previous {
                let _ = previous.recv().await;
            }
            let missing = cx
                .background_spawn(async move {
                    checks
                        .into_iter()
                        .filter(|(_, _, path, nonempty)| !has_disk_copy(path, *nonempty))
                        .collect::<Vec<_>>()
                })
                .await;
            let Ok(Some(work)) = weak.update_in(cx, |s, w, cx| {
                // Other tabs may have changed in the meantime. A missing
                // disk copy still needs protection if its own version matches.
                let mut protected = false;
                for (id, revision, path, _) in missing {
                    if let Some(tab) = s.tabs.iter_mut().find(|t| t.id == id)
                        && tab.revision == revision
                        && tab.doc.path.as_ref() == Some(&path)
                        && tab.disk_check(cx).is_some()
                    {
                        tab.keep_missing();
                        protected = true;
                    }
                }
                if protected {
                    s.sync_title(w);
                    cx.notify();
                }
                if !s.exit_is_current(generation, cx) {
                    if protected {
                        s.schedule(cx);
                    }
                    return None;
                }
                s.record_bounds(w, cx);
                Some(s.write_snapshot(cx))
            }) else {
                return;
            };
            let result = work.await;
            let _ = weak.update_in(cx, |s, w, cx| {
                if result.is_err() && s.checkpoints.generation == generation {
                    s.finish_exit(result, cx);
                } else if s.exit_is_current(generation, cx) && s.finish_exit(result, cx) {
                    w.remove_window();
                }
            });
        })
        .detach();
        false
    }

    // Synchronous barrier for deterministic snapshot assertions and bench probes.
    #[cfg(any(feature = "bench", all(test, feature = "ui-tests")))]
    pub(super) fn flush(&mut self, cx: &mut Cx) -> bool {
        if self.loading {
            return true;
        }
        if self.checkpoints.closing || !self.can_exit(cx) {
            return false;
        }
        let generation = self.begin_exit();
        for tab in &mut self.tabs {
            tab.protect_missing(cx);
        }
        let result = self.store.commit(generation, self.snapshot(cx));
        self.finish_exit(result, cx)
    }
}

#[cfg(all(test, feature = "ui-tests"))]
mod tests;
