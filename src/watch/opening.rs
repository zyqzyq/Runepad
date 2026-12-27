//! Preserve events between a background open and installing the new tab.
//! The canonical path may be unknown until the last file in a batch is ready.
use super::Changes;
use std::{
    cell::RefCell,
    collections::VecDeque,
    path::{Path, PathBuf},
    rc::{Rc, Weak},
};

const MAX_BATCHES: usize = 8;
const MAX_BATCH_BYTES: usize = 128 * 1024;

#[derive(Default)]
struct Recent {
    sequence: u64,
    batches: VecDeque<Changes>,
}

// Only pending foreground callbacks own this data. Cancellation or a retry
// drops its ticket, freeing all retained paths when the last open ends.
#[derive(Default)]
pub(super) struct Openings(Weak<RefCell<Recent>>);

pub(crate) struct Opening {
    start: u64,
    recent: Rc<RefCell<Recent>>,
}

impl Openings {
    pub(super) fn begin(&mut self) -> Opening {
        let recent = self.0.upgrade().unwrap_or_else(|| {
            let recent = Rc::new(RefCell::new(Recent::default()));
            self.0 = Rc::downgrade(&recent);
            recent
        });
        let start = recent.borrow().sequence;
        Opening { start, recent }
    }

    pub(super) fn record(&self, mut changes: Changes) {
        let Some(recent) = self.0.upgrade() else {
            return;
        };
        let mut recent = recent.borrow_mut();
        recent.sequence += 1;
        // Folder listing changes do not invalidate a sibling's file bytes.
        changes.folders = Default::default();
        let bytes = [
            &changes.paths,
            &changes.replaced,
            &changes.registered,
            &changes.recovered,
        ]
        .into_iter()
        .map(|set| {
            set.capacity() * size_of::<PathBuf>() + set.iter().map(PathBuf::capacity).sum::<usize>()
        })
        .sum::<usize>();
        if changes.all || bytes > MAX_BATCH_BYTES {
            // Crossing a gap forces a fresh check only for older requests.
            recent.batches.clear();
            return;
        }
        if recent.batches.len() == MAX_BATCHES {
            recent.batches.pop_front();
        }
        recent.batches.push_back(changes);
    }
}

impl Opening {
    pub(crate) fn matches(&self, path: &Path) -> bool {
        let recent = self.recent.borrow();
        let count = recent.sequence - self.start;
        count > recent.batches.len() as u64
            || recent
                .batches
                .iter()
                .rev()
                .take(count as usize)
                .any(|changes| changes.matches(path))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::watch::Event;

    fn created(path: &str) -> Changes {
        let mut changes = Changes::default();
        changes.add(Event::Disk(
            notify::Event::new(notify::EventKind::Create(notify::event::CreateKind::Any))
                .add_path(path.into()),
        ));
        changes
    }

    #[test]
    fn concurrent_opens_only_see_their_own_interval_and_release_history_on_drop() {
        let mut pending = Openings::default();
        pending.record(created("old"));
        assert!(pending.0.upgrade().is_none());
        let first = pending.begin();
        pending.record(created("parent"));
        let later = pending.begin();
        pending.record(created("new.txt"));
        assert!(!first.matches(Path::new("old")));
        assert!(first.matches(Path::new("parent/file.txt")));
        assert!(!later.matches(Path::new("parent/file.txt")));
        assert!(later.matches(Path::new("new.txt")));
        drop(first);
        drop(later);
        assert!(pending.0.upgrade().is_none());
        assert!(!pending.begin().matches(Path::new("new.txt")));
    }

    #[test]
    fn a_gap_or_oversized_batch_only_forces_older_opens_to_recheck() {
        let mut pending = Openings::default();
        let old = pending.begin();
        for _ in 0..MAX_BATCHES {
            pending.record(created("sibling"));
        }
        assert!(!old.matches(Path::new("note")));
        let recent = pending.begin();
        pending.record(created("sibling"));
        assert!(old.matches(Path::new("note")));
        assert!(!recent.matches(Path::new("note")));
        pending.record(created(&"x".repeat(MAX_BATCH_BYTES + 1)));
        assert!(recent.matches(Path::new("note")));
        let fresh = pending.begin();
        assert!(!fresh.matches(Path::new("note")));
        pending.record(Changes {
            all: true,
            ..Default::default()
        });
        assert!(fresh.matches(Path::new("note")));
    }
}
