//! Per-tab arbitration for automatic checks, explicit reloads and saves.
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Request {
    token: u64,
    explicit: bool,
}

#[derive(Debug, PartialEq)]
pub(super) enum Completion {
    Obsolete,
    Retry,
    Apply { recheck: bool },
}

#[derive(Default)]
pub(super) struct Reads {
    next: u64,
    active: HashMap<usize, Request>,
    pending: HashSet<usize>,
}

impl Reads {
    pub(super) fn reading(&self, id: usize) -> bool {
        self.active.contains_key(&id)
    }

    pub(super) fn reloading(&self, id: usize) -> bool {
        self.active.get(&id).is_some_and(|r| r.explicit)
    }

    pub(super) fn current(&self, id: usize, request: Request) -> bool {
        self.active.get(&id) == Some(&request)
    }

    pub(super) fn recheck(&mut self, id: usize) {
        self.pending.insert(id);
    }

    pub(super) fn take_recheck(&mut self, id: usize) -> bool {
        self.pending.remove(&id)
    }

    pub(super) fn begin(&mut self, id: usize, explicit: bool, saving: bool) -> Option<Request> {
        // Only an explicit decoder/reload can supersede a running read.
        // A burst of notifications needs just one fresh look after it ends.
        if saving || (!explicit && self.reading(id)) {
            self.recheck(id);
            return None;
        }
        self.next += 1;
        let request = Request {
            token: self.next,
            explicit,
        };
        self.active.insert(id, request);
        self.pending.remove(&id);
        Some(request)
    }

    pub(super) fn finish(&mut self, id: usize, request: Request) -> Completion {
        if !self.current(id, request) {
            return Completion::Obsolete;
        }
        self.active.remove(&id);
        let recheck = self.take_recheck(id);
        if recheck && !request.explicit {
            // The next read replaces this result, including transient errors.
            // Applying the older body first could erase undo history twice.
            Completion::Retry
        } else {
            Completion::Apply { recheck }
        }
    }

    pub(super) fn cancel_for_save(&mut self, id: usize) {
        if self.active.remove(&id).is_some() {
            self.recheck(id);
        }
    }

    pub(super) fn forget(&mut self, id: usize) {
        self.active.remove(&id);
        self.pending.remove(&id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_burst_yields_one_fresh_check_without_replacing_the_inflight_task() {
        let mut reads = Reads::default();
        let first = reads.begin(7, false, false).unwrap();
        for _ in 0..100 {
            assert!(reads.begin(7, false, false).is_none());
        }
        assert!(reads.current(7, first));
        let other = reads.begin(8, false, false).unwrap();
        assert_eq!(reads.finish(8, other), Completion::Apply { recheck: false });
        assert_eq!(reads.finish(7, first), Completion::Retry);
        let retry = reads.begin(7, false, false).unwrap();
        assert_eq!(reads.finish(7, retry), Completion::Apply { recheck: false });
    }

    #[test]
    fn explicit_reload_wins_and_its_followup_survives_an_older_callback() {
        let mut reads = Reads::default();
        let first = reads.begin(7, false, false).unwrap();
        let manual = reads.begin(7, true, false).unwrap();
        assert!(reads.begin(7, false, false).is_none());
        assert_eq!(reads.finish(7, first), Completion::Obsolete);
        assert!(reads.reloading(7));
        assert_eq!(reads.finish(7, manual), Completion::Apply { recheck: true });
        assert!(!reads.reading(7));
        assert!(!reads.take_recheck(7));
    }

    #[test]
    fn a_save_owns_the_followup_and_closing_forgets_it() {
        let mut reads = Reads::default();
        let old = reads.begin(7, false, false).unwrap();
        reads.cancel_for_save(7);
        assert!(reads.begin(7, false, true).is_none());
        assert_eq!(reads.finish(7, old), Completion::Obsolete);
        assert!(reads.take_recheck(7));
        assert!(!reads.take_recheck(7));
        let current = reads.begin(7, false, false).unwrap();
        assert!(reads.begin(7, false, false).is_none());
        reads.forget(7);
        assert_eq!(reads.finish(7, current), Completion::Obsolete);
        assert!(!reads.take_recheck(7));
    }
}
