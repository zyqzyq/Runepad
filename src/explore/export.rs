//! GPUI takes ownership of a String for the clipboard and for a new editor.
//! Assemble large exports before enabling those actions, then move the text
//! directly into the user's chosen destination. Keep at most one ready copy
//! for the visible report, bounded by the engine's byte and row limits.
use super::*;

const INLINE_BYTES: usize = 64 * 1024;
const INLINE_ROWS: usize = 512;

pub(super) enum Export {
    Inline,
    Preparing { ticket: Arc<()>, _job: Task<()> },
    Ready(String),
}

fn assemble(
    rows: Vec<Arc<engine::Hit>>,
    bytes: usize,
    ticket: &std::sync::Weak<()>,
) -> Option<String> {
    if ticket.strong_count() == 0 {
        return None;
    }
    let mut text = String::with_capacity(bytes);
    for (i, row) in rows.iter().enumerate() {
        if ticket.strong_count() == 0 {
            return None;
        }
        if i != 0 {
            text.push('\n');
        }
        let mut line = row.line.as_str();
        while line.len() > INLINE_BYTES {
            let end = line.floor_char_boundary(INLINE_BYTES);
            text.push_str(&line[..end]);
            if ticket.strong_count() == 0 {
                return None;
            }
            line = &line[end..];
        }
        text.push_str(line);
    }
    Some(text)
}

impl Panel {
    pub(super) fn prepare_export(&mut self, cx: &mut Cx) {
        self.export = Export::Inline;
        if !self.complete() || self.scope == Scope::Names || self.report.matches == 0 {
            return;
        }
        let bytes = self.report.matching().map(|h| h.line.len()).sum::<usize>()
            + self.report.matches.saturating_sub(1);
        if bytes <= INLINE_BYTES && self.report.matches <= INLINE_ROWS {
            return;
        }
        let rows = self.report.matching().cloned().collect();
        // Excluding a file can invalidate an export without changing the
        // search request. Each assembly therefore has its own lifetime.
        let ticket = Arc::new(());
        let pending = Arc::downgrade(&ticket);
        let job = cx.spawn(async move |weak, cx| {
            let worker = pending.clone();
            let Some(text) = cx
                .background_spawn(async move { assemble(rows, bytes, &worker) })
                .await
            else {
                return;
            };
            let _ = weak.update(cx, |s, cx| {
                if let Some(panel) = &mut s.explore.panel
                    && let Export::Preparing { ticket, .. } = &panel.export
                    && pending.ptr_eq(&Arc::downgrade(ticket))
                    && panel.complete()
                {
                    panel.export = Export::Ready(text);
                    cx.notify();
                }
            });
        });
        self.export = Export::Preparing { ticket, _job: job };
    }
}
