//! A clean editor can still hold the last usable copy. Probe it without
//! blocking input, and keep the remaining close queue attached to this tab.
use super::*;

pub(super) enum Action {
    Requested(Batch),
    // A dialog or IME may have stopped the close. Still report loss of
    // the newly written file, but only resume if the queue remains valid.
    AfterSave(Option<Batch>),
    ProtectOnly,
}

impl Workspace {
    pub(super) fn probe_close(
        &mut self,
        index: usize,
        action: Action,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        let tab = &mut self.tabs[index];
        let Some((path, nonempty)) = tab.disk_check(cx) else {
            return;
        };
        let path = path.to_owned();
        let id = tab.id;
        let version = tab.save_revision();
        let check = cx.background_spawn(async move {
            let present = has_disk_copy(&path, nonempty);
            (path, present)
        });
        tab.pending_close = Some(cx.spawn_in(w, async move |weak, cx| {
            let (path, present) = check.await;
            let _ = weak.update_in(cx, |s, w, cx| {
                let Some(index) = s.tabs.iter().position(|t| t.id == id) else {
                    return;
                };
                let tab = &mut s.tabs[index];
                if tab.pending_close.take().is_none()
                    || tab.saving
                    || tab.save_revision() != version
                    || tab.doc.path.as_ref() != Some(&path)
                    || tab.disk_check(cx).is_none()
                    || s.watch.reloading(id)
                {
                    return;
                }
                // The watcher can lag a deletion or truncation. Protect the
                // body before checking for a new pin, dialog or composition.
                if !present {
                    tab.keep_missing();
                    s.sync_title(w);
                    s.schedule(cx);
                    cx.notify();
                }
                let mut batch = match action {
                    Action::AfterSave(_) if !present => {
                        let mut message = s.tr(
                            "写入后文件已丢失或被截空。已保留草稿，请另存。",
                            "The file disappeared or was truncated after saving. Draft kept. Save As elsewhere.",
                        ).to_owned();
                        if let Some(detail) = &s.notice {
                            message.push(' ');
                            message.push_str(detail);
                        }
                        return s.warn_tab(index, &message, cx);
                    }
                    Action::ProtectOnly | Action::AfterSave(None) => return,
                    Action::Requested(batch) | Action::AfterSave(Some(batch)) => batch,
                };
                if let Some(reason) = s.close_blocked(cx) {
                    return s.warn(reason.into(), cx);
                }
                if matches!(batch, Batch::Close(_)) && s.tabs[index].tools.pinned {
                    return s.run_batch(batch, w, cx);
                }
                if present {
                    s.remove(index, w, cx);
                } else {
                    // Re-enter the ordinary dirty-tab prompt with the same
                    // single/batch pin semantics and stable ID.
                    match &mut batch {
                        Batch::CloseOne(next) => *next = Some(id),
                        Batch::Close(rest) => rest.push_front(id),
                        Batch::Save(_) => return,
                    }
                }
                s.run_batch(batch, w, cx);
            });
        }));
    }
}
