//! One window-local result snapshot. No document handles or file contents
//! beyond the engine's bounded excerpts and matched lines are retained.
use super::*;
use std::ops::Range;

impl Explore {
    pub(super) fn stash(&mut self) {
        if let Some(mut panel) = self.panel.take()
            && panel.location.is_none()
            && panel.scope != Scope::Lines
            && !panel.report.rows.is_empty()
        {
            panel.previous = None;
            panel.export = Export::Inline;
            if panel.job.is_some() {
                panel.cancel();
            }
            self.saved = Some(Box::new(panel));
        }
    }
}

impl Panel {
    pub(super) fn add_files(&mut self, rows: Range<usize>) {
        // Single-line files need no second row. Multiple rows of the same
        // source, including context, share one heading and exclusion action.
        if !matches!(self.scope, Scope::Folders | Scope::Open) {
            self.rows.extend(rows.map(ResultRow::Hit));
            return;
        }
        let mut first = rows.start;
        for file in self.report.rows[rows].chunk_by(|a, b| Arc::ptr_eq(&a.source, &b.source)) {
            if file.len() > 1 {
                let matches = file.iter().filter(|r| !r.spans.is_empty()).count();
                self.rows.push(ResultRow::File { first, matches });
            }
            if !self.folded_files.contains(&first) {
                self.rows
                    .extend((first..first + file.len()).map(ResultRow::Hit));
            }
            first += file.len();
        }
    }

    // Physically discard the source, so exports and later navigation cannot
    // accidentally include hidden lines. Preserve root counts and folds.
    fn remove_sources(&mut self, remove: impl Fn(&Arc<engine::Source>) -> bool) -> bool {
        if !self.report.rows.iter().any(|row| remove(&row.source)) {
            return false;
        }
        let mut counts = Vec::with_capacity(self.report.rows.len() + 1);
        counts.push((0usize, 0usize));
        let mut folded = std::collections::HashSet::new();
        let mut kept = 0;
        let mut matched = 0;
        let mut old = 0;
        self.report.rows.retain(|row| {
            let retain = !remove(&row.source);
            if retain {
                if self.folded_files.contains(&old) {
                    folded.insert(kept);
                }
                kept += 1;
                matched += usize::from(!row.spans.is_empty());
            }
            counts.push((kept, matched));
            old += 1;
            retain
        });
        // Keep the cursor attached to its source even when an earlier
        // document was removed. Deleted rows have a zero-width prefix delta.
        let remap = |i: usize| (counts[i].0 != counts[i + 1].0).then_some(counts[i].0);
        let current = self.rows.get(self.selected).and_then(|row| match *row {
            ResultRow::Folder(_) => Some(*row),
            ResultRow::File { first, matches } => Some(ResultRow::File {
                first: remap(first)?,
                matches,
            }),
            ResultRow::Hit(raw) => remap(raw).map(ResultRow::Hit),
        });
        for group in &mut self.report.groups {
            let (start, before) = counts[group.rows.start];
            let (end, after) = counts[group.rows.end];
            group.rows = start..end;
            group.matches = after - before;
        }
        self.report.matches = matched;
        self.folded_files = folded;
        self.visited = self.visited.and_then(|(raw, at)| Some((remap(raw)?, at)));
        self.rebuild_rows();
        self.selected = current
            .and_then(|item| self.rows.iter().position(|row| *row == item))
            .unwrap_or_else(|| self.selected.min(self.rows.len().saturating_sub(1)));
        self.scroll
            .scroll_to_item(self.selected, ScrollStrategy::Nearest);
        true
    }

    pub(super) fn source_at(&self, index: usize) -> Option<&Arc<engine::Source>> {
        match *self.rows.get(index)? {
            ResultRow::Folder(_) => None,
            ResultRow::Hit(i) | ResultRow::File { first: i, .. } => {
                Some(&self.report.rows.get(i)?.source)
            }
        }
    }

    fn step_match(&self, next: bool) -> Option<(usize, usize)> {
        let count = self.rows.len();
        if count == 0 {
            return None;
        }
        let occurrences = |hit: usize| {
            let spans = self.report.rows[hit].spans.len();
            if self.scope == Scope::Names {
                spans.min(1)
            } else {
                spans
            }
        };
        if let Some((raw, at)) = self.visited
            && self.rows.get(self.selected) == Some(&ResultRow::Hit(raw))
        {
            if next && at + 1 < occurrences(raw) {
                return Some((self.selected, at + 1));
            }
            if !next && at > 0 {
                return Some((self.selected, at - 1));
            }
        }
        let skip = usize::from(self.visited.is_some() || !next);
        for offset in skip..count + skip {
            let i = (self.selected + if next { offset } else { count - offset }) % count;
            if let ResultRow::Hit(raw) = self.rows[i] {
                let n = occurrences(raw);
                if n != 0 {
                    return Some((i, if next { 0 } else { n - 1 }));
                }
            }
        }
        None
    }
}

impl Workspace {
    // Unsaved text from an edited/closed tab must not reappear on reopening
    // the results or get exported from an obsolete snapshot.
    pub(super) fn prune_explore(&mut self, cx: &mut Cx) -> bool {
        let message = self.tr(
            "已移除有变化的文档，请刷新查找。",
            "Changed documents removed. Refresh the search.",
        );
        let Some(p) = self.explore.panel.as_mut() else {
            return false;
        };
        if p.job.is_some() || p.location.is_some() || p.report.rows.is_empty() {
            return false;
        }
        let tabs: std::collections::HashMap<_, _> =
            self.tabs.iter().map(|tab| (tab.id, tab)).collect();
        let changed = p.remove_sources(|s| {
            matches!(s.version, Version::Editor(id, _) if !tabs.get(&id).is_some_and(|t| s.matches_editor(t)))
        });
        if changed {
            p.note = Some(message);
            p.prepare_export(cx);
        }
        changed
    }

    pub(crate) fn recall_explore(&mut self, w: &mut Window, cx: &mut Cx) {
        if !self.can_explore(w, cx) {
            return;
        }
        let Some(mut saved) = self.explore.saved.take() else {
            return self.show_explore(Scope::Folders, w, cx);
        };
        self.explore.location_request += 1;
        self.explore.jump = None;
        self.title_menu = None;
        saved.previous = match self.explore.panel.take() {
            Some(mut active) => active.previous.take(),
            None => w.focused(cx),
        };
        saved.query.update(cx, |query, cx| {
            query.focus_handle(cx).focus(w, cx);
            query.select_all(w, cx);
        });
        self.explore.panel = Some(*saved);
        if !self.prune_explore(cx)
            && let Some(panel) = &mut self.explore.panel
        {
            panel.prepare_export(cx);
        }
        cx.notify();
    }

    pub(crate) fn step_explore_match(&mut self, next: bool, w: &mut Window, cx: &mut Cx) {
        if !self.can_explore(w, cx) {
            return;
        }
        let visible = self.explore.visible();
        let Some(panel) = self
            .explore
            .panel
            .as_ref()
            .or(self.explore.saved.as_deref())
        else {
            return self.show_explore(Scope::Folders, w, cx);
        };
        if panel.location.is_some() || panel.scope == Scope::Lines {
            return;
        }
        let Some((index, occurrence)) = panel.step_match(next) else {
            if !visible {
                self.recall_explore(w, cx);
            }
            return;
        };
        self.explore.location_request += 1;
        self.explore.jump = None;
        if !visible {
            self.explore.panel = self.explore.saved.take().map(|p| *p);
        }
        self.open_result_at(index, occurrence, w, cx);
    }

    pub(super) fn exclude_file(
        &mut self,
        index: usize,
        source: &Arc<engine::Source>,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        if !self.can_explore(w, cx) {
            return;
        }
        let Some(panel) = self.explore.panel.as_mut() else {
            return;
        };
        if panel.job.is_some()
            || panel.location.is_some()
            || panel.scope == Scope::Lines
            || !panel
                .source_at(index)
                .is_some_and(|shown| Arc::ptr_eq(shown, source))
        {
            return;
        }
        panel.remove_sources(|s| Arc::ptr_eq(s, source));
        panel.prepare_export(cx);
        panel.note = None;
        panel.query.focus_handle(cx).focus(w, cx);
        cx.notify();
    }

    pub(super) fn forget_explore(&mut self, w: &mut Window, cx: &mut Cx) {
        if !self.can_explore(w, cx) {
            return;
        }
        self.explore.saved = None;
        self.explore.jump = None;
        self.explore.location_request += 1;
        if let Some(mut panel) = self.explore.panel.take() {
            if let Some(focus) = panel.previous.take().filter(|f| f.is_rendered(w)) {
                focus.focus(w, cx);
            } else {
                self.focus_before_open(w, cx);
            }
        }
        cx.notify();
    }
}
