//! A filter belongs to the live, bounded tail, independently of whole-file find.
//! Absolute offsets keep highlights stable as the start of the tail advances.
use super::{pages::Page, *};
use regex::{Regex, RegexBuilder};
use std::{collections::BTreeSet, ops::Range};

mod controls;
pub(super) use controls::Panel;

#[derive(Clone, Default, PartialEq, Eq)]
pub(super) struct Rule {
    include: String,
    exclude: String,
    sensitive: bool,
    context: bool,
}

fn terms(raw: &str) -> impl Iterator<Item = &str> {
    raw.split('|').map(str::trim).filter(|s| !s.is_empty())
}

const MAX_RULE_BYTES: usize = 512;

fn valid(raw: &str) -> bool {
    raw.len() <= MAX_RULE_BYTES && !raw.contains(['\r', '\n']) && terms(raw).count() <= 6
}

struct Matcher {
    rule: Rule,
    include: Option<Regex>,
    exclude: Option<Regex>,
}

impl Matcher {
    fn new(rule: Rule) -> Result<Self, ()> {
        let compile = |text: &str| {
            if !valid(text) {
                return Err(());
            }
            let parts: Vec<_> = terms(text)
                .map(|term| format!("({})", regex::escape(term)))
                .collect();
            if parts.is_empty() {
                return Ok(None);
            }
            RegexBuilder::new(&parts.join("|"))
                .case_insensitive(!rule.sensitive)
                .size_limit(2 << 20)
                .build()
                .map(Some)
                .map_err(|_| ())
        };
        Ok(Self {
            include: compile(&rule.include)?,
            exclude: compile(&rule.exclude)?,
            rule,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Mark {
    bytes: Range<u64>,
    color: usize,
}

pub(super) struct Index {
    pub page: Arc<Page>,
    matcher: Arc<Matcher>,
    pub visible: Vec<usize>,
    hits: Vec<u64>,
    marks: Vec<Mark>,
}

impl Index {
    fn build(page: Arc<Page>, rule: &Rule, old: Option<&Arc<Self>>) -> Result<Arc<Self>, ()> {
        let old = old.filter(|old| old.matcher.rule == *rule);
        if let Some(index) = old.filter(|old| Arc::ptr_eq(&page, &old.page)) {
            return Ok(index.clone());
        }
        let matcher = match old {
            Some(old) => old.matcher.clone(),
            None => Arc::new(Matcher::new(rule.clone())?),
        };
        let mut index = Self {
            matcher,
            page,
            visible: Vec::new(),
            hits: Vec::new(),
            marks: Vec::new(),
        };
        let mut resume = 0;
        if let Some(old) = old
            && let Some(span) = index.overlap(old)
        {
            let first = index.row_at(span.start);
            resume = index.row_at(span.end);
            index.match_rows(0..first);
            let old_first = old.row_at(span.start);
            let old_end = old.row_at(span.end);
            let from = old.visible.partition_point(|&i| i < old_first);
            let to = old.visible.partition_point(|&i| i < old_end);
            index.visible.extend(
                old.visible[from..to]
                    .iter()
                    .map(|&i| first + (i - old_first)),
            );
            let hits = |offset| old.hits.partition_point(|&i| i < offset);
            index
                .hits
                .extend_from_slice(&old.hits[hits(span.start)..hits(span.end)]);
            let marks = |offset| old.marks.partition_point(|m| m.bytes.start < offset);
            index
                .marks
                .extend_from_slice(&old.marks[marks(span.start)..marks(span.end)]);
        }
        index.match_rows(resume..index.page.rows.len());
        Ok(Arc::new(index))
    }

    fn row_at(&self, offset: u64) -> usize {
        self.page
            .rows
            .partition_point(|r| self.page.start + (r.start as u64) < offset)
    }

    // Only reuse whole, byte-identical lines. Re-evaluate a clipped first
    // line, an unfinished last line, and any newly appended text.
    fn overlap(&self, old: &Self) -> Option<Range<u64>> {
        self.page.additions(&old.page)?;
        let len = old.page.end.checked_sub(self.page.start)? as usize;
        let shared = self.page.text.get(..len)?;
        let start = if self.page.start == old.page.start {
            0
        } else {
            shared.find('\n')? + 1
        };
        let end = shared.rfind('\n')? + 1;
        (start < end).then_some(self.page.start + start as u64..self.page.start + end as u64)
    }

    fn match_rows(&mut self, rows: Range<usize>) {
        let mut first = rows.start;
        let pattern = self.matcher.include.as_ref();
        let mut locs = pattern.map(Regex::capture_locations);
        while first < rows.end {
            let line = line_rows(&self.page, first);
            first = line.end;
            let span = line_bytes(&self.page, &line);
            let text = &self.page.text[span.clone()];
            if self
                .matcher
                .exclude
                .as_ref()
                .is_some_and(|re| re.is_match(text))
            {
                continue;
            }
            let base = self.page.start + span.start as u64;
            let mut matched = pattern.is_none();
            if let (Some(re), Some(locations)) = (pattern, locs.as_mut()) {
                let mut at = 0;
                while let Some(found) = re.captures_read_at(locations, text, at) {
                    let color = (1..locations.len())
                        .position(|i| locations.get(i).is_some())
                        .unwrap_or_default();
                    self.marks.push(Mark {
                        bytes: base + found.start() as u64..base + found.end() as u64,
                        color,
                    });
                    matched = true;
                    at = found.end();
                }
            }
            if matched {
                self.hits.push(base);
            }
            if matched || self.matcher.rule.context {
                self.visible.extend(line);
            }
        }
    }

    pub fn styled(&self, text: &str, offset: u64, p: ui::Palette) -> StyledText {
        let colors = [
            p.accent,
            p.folder,
            p.code,
            p.markup,
            rgb(0xcd4567).into(),
            rgb(0x389745).into(),
        ];
        let end = offset + text.len() as u64;
        let from = self.marks.partition_point(|mark| mark.bytes.end <= offset);
        let highlights = self.marks[from..]
            .iter()
            .take_while(|mark| mark.bytes.start < end)
            .map(|mark| {
                let ink = colors[mark.color];
                let lo = mark.bytes.start.saturating_sub(offset) as usize;
                let hi = (mark.bytes.end.min(end) - offset) as usize;
                (
                    lo..hi,
                    HighlightStyle {
                        color: Some(ink),
                        background_color: Some(ink.opacity(0.16)),
                        font_weight: Some(FontWeight::SEMIBOLD),
                        ..Default::default()
                    },
                )
            });
        StyledText::new(text.to_owned()).with_highlights(highlights)
    }

    // The caller verifies overlap first. Keep this on the filter worker:
    // an unfinished line can itself be as long as a whole tail page.
    fn added_since(&self, old: &Self) -> usize {
        let end = old.page.end;
        let split = self.hits.partition_point(|&start| start < end);
        let new_lines = self.hits.len() - split;
        // With a gap between snapshots, the first visible line may continue
        // a previously counted line. Only claim a lower bound for that poll.
        if self.page.start > end
            || (self.page.start == end
                && !old.page.text.is_empty()
                && !old.page.text.ends_with('\n'))
        {
            return new_lines
                .saturating_sub(usize::from(self.hits.first() == Some(&self.page.start)));
        }
        if old.page.text.ends_with('\n') || old.page.text.is_empty() {
            return new_lines;
        }
        let last = line_rows(&old.page, old.page.rows.len() - 1).start;
        let start = old.page.start + old.page.rows[last].start as u64;
        if self.page.end <= end || old.hits.last() == Some(&start) {
            return new_lines;
        }
        let joined = if self.page.start <= start {
            self.hits[..split].last() == Some(&start)
        } else {
            // The new left edge cut through the unfinished line. The lost
            // prefix might carry an exclusion, or part of an include term.
            // Reconstruct at most one line from the two bounded snapshots.
            let suffix = &self.page.text[(end - self.page.start) as usize..];
            let mut line = old.page.text[old.page.rows[last].start..].to_owned();
            line.push_str(suffix.split('\n').next().unwrap_or_default());
            let line = line.trim_end_matches('\r');
            self.matcher
                .include
                .as_ref()
                .is_none_or(|re| re.is_match(line))
                && !self
                    .matcher
                    .exclude
                    .as_ref()
                    .is_some_and(|re| re.is_match(line))
        };
        new_lines + usize::from(joined)
    }

    pub fn visible_text(&self) -> String {
        let mut result = String::new();
        let mut next = 0;
        for (i, &row) in self.visible.iter().enumerate() {
            if row < next {
                continue;
            }
            if i > 0 {
                result.push('\n');
            }
            let line = line_rows(&self.page, row);
            next = line.end;
            result.push_str(&self.page.text[line_bytes(&self.page, &line)]);
        }
        result
    }
}

// Only a physical line ending leaves a gap between display chunks.
fn line_rows(page: &Page, row: usize) -> Range<usize> {
    let mut span = row..row + 1;
    let rows = &page.rows;
    while span.start > 0 && rows[span.start - 1].end == rows[span.start].start {
        span.start -= 1;
    }
    while span.end < rows.len() && rows[span.end - 1].end == rows[span.end].start {
        span.end += 1;
    }
    span
}

fn line_bytes(page: &Page, rows: &Range<usize>) -> Range<usize> {
    page.rows[rows.start].start..page.rows[rows.end - 1].end
}

#[derive(Default)]
pub(super) struct Selection {
    pub rows: Arc<BTreeSet<usize>>,
    anchor: Option<usize>,
    cursor: Option<usize>,
}

impl Selection {
    pub fn selected(rows: &BTreeSet<usize>, page: &Page, index: usize) -> bool {
        !rows.is_empty() && rows.contains(&line_rows(page, index).start)
    }

    fn toggle(&mut self, page: &Page, filter: Option<&Index>, i: usize, shift: bool) {
        let rows = Arc::make_mut(&mut self.rows);
        let anchor = self.anchor.unwrap_or(i);
        self.cursor = Some(i);
        let row = |n| filter.map_or(n, |view| view.visible[n]);
        if shift {
            for pos in i.min(anchor)..=i.max(anchor) {
                rows.insert(line_rows(page, row(pos)).start);
            }
        } else {
            let line = line_rows(page, row(i)).start;
            if !rows.remove(&line) {
                rows.insert(line);
            }
            self.anchor = Some(i);
        }
    }

    fn extract(&self, page: &Page) -> String {
        let mut output = String::new();
        for (i, &row) in self.rows.iter().enumerate() {
            if i > 0 {
                output.push('\n');
            }
            output.push_str(&page.text[line_bytes(page, &line_rows(page, row))]);
        }
        output
    }
}

#[cfg(test)]
mod tests;
