//! Select the exact spelling at the caret. Unlike panel searches these
//! commands neither normalize Unicode nor expand backslash escapes.
use super::*;
use std::{
    borrow::Cow,
    sync::atomic::{AtomicBool, Ordering},
};

const WINDOW: usize = 8 * 1024;
const FOREGROUND: usize = 64 * 1024;

fn word_edges(text: &Rope, r: &Range<usize>, words: WordRules) -> bool {
    !text
        .chars_at(r.start)
        .prev()
        .is_some_and(|c| words.contains(c))
        && !text
            .chars_at(r.end)
            .next()
            .is_some_and(|c| words.contains(c))
}

fn same_text(text: &Rope, needle: &Range<usize>, at: usize, cancelled: &AtomicBool) -> bool {
    let mut left = needle.start;
    let mut right = at;
    while left < needle.end {
        let end = text.ceil_char_boundary((left + WINDOW).min(needle.end));
        let to = right + (end - left);
        if cancelled.load(Ordering::Relaxed)
            || !text.is_char_boundary(to)
            || text.slice(left..end) != text.slice(right..to)
        {
            return false;
        }
        left = end;
        right = to;
    }
    true
}

// Large selections can span almost the entire document. Use a rolling
// fingerprint as a filter, then verify every candidate against the Rope.
// Two byte iterators replace a contiguous copy of the sliding window.
fn scan_long(
    text: &Rope,
    span: Range<usize>,
    needle: &Range<usize>,
    whole: Option<WordRules>,
    cancelled: &AtomicBool,
    mut accept: impl FnMut(Range<usize>) -> bool,
) {
    const BASE: u64 = 16_777_619;
    let mut target = 0_u64;
    let mut power = 1_u64;
    for (i, byte) in text.slice(needle.clone()).bytes().enumerate() {
        if i % WINDOW == 0 && cancelled.load(Ordering::Relaxed) {
            return;
        }
        target = target.wrapping_mul(BASE).wrapping_add(u64::from(byte));
        power = power.wrapping_mul(BASE);
    }
    let mut outgoing = text.bytes_at(span.start);
    let mut current = 0_u64;
    let mut resume = needle.len();
    for (i, byte) in text.slice(span.clone()).bytes().enumerate() {
        if i % WINDOW == 0 && cancelled.load(Ordering::Relaxed) {
            return;
        }
        current = current.wrapping_mul(BASE).wrapping_add(u64::from(byte));
        if i >= needle.len() {
            let Some(old) = outgoing.next() else { return };
            current = current.wrapping_sub(power.wrapping_mul(u64::from(old)));
        }
        if i + 1 < resume || current != target {
            continue;
        }
        let end = span.start + i + 1;
        let r = end - needle.len()..end;
        if text.is_char_boundary(r.start) && same_text(text, needle, r.start, cancelled) {
            resume = i + 1 + needle.len();
            if whole.is_none_or(|words| word_edges(text, &r, words)) && accept(r) {
                return;
            }
        }
    }
}

// Like str::match_indices, consume even the matches rejected by the caller.
// Resume at the first untested UTF-8 boundary, never inside the last match.
fn scan(
    text: &Rope,
    span: Range<usize>,
    needle: &Range<usize>,
    whole: Option<WordRules>,
    cancelled: &AtomicBool,
    mut accept: impl FnMut(Range<usize>) -> bool,
) {
    if needle.is_empty() || span.len() < needle.len() || cancelled.load(Ordering::Relaxed) {
        return;
    }
    if needle.len() > WINDOW {
        return scan_long(text, span, needle, whole, cancelled, accept);
    }
    let needle: Cow<'_, str> = text.slice(needle.clone()).into();
    let mut start = span.start;
    while span.end - start >= needle.len() && !cancelled.load(Ordering::Relaxed) {
        // Double long needles so a boundary overlap never leads to quadratic work.
        let end = text.ceil_char_boundary((start + WINDOW.max(needle.len() * 2)).min(span.end));
        let block: Cow<'_, str> = text.slice(start..end).into();
        let mut resume = text.ceil_char_boundary(end - needle.len() + 1);
        for (offset, _) in block.match_indices(needle.as_ref()) {
            let at = start + offset;
            resume = resume.max(at + needle.len());
            if let Some(words) = whole {
                let local = offset..offset + needle.len();
                if !words.whole_word(&block, &local)
                    || (offset == 0 && text.chars_at(at).prev().is_some_and(|c| words.contains(c)))
                    || (local.end == block.len()
                        && text.chars_at(end).next().is_some_and(|c| words.contains(c)))
                {
                    continue;
                }
            }
            if accept(at..at + needle.len()) {
                return;
            }
        }
        start = resume;
    }
}

fn select(
    text: &Rope,
    mut selections: Selections,
    words: WordRules,
    all: bool,
    cancelled: &AtomicBool,
) -> Option<Selections> {
    let stopped = || cancelled.load(Ordering::Relaxed);
    if stopped() {
        return None;
    }
    let mut primary = selections.first()?.0.clone();
    if primary.is_empty() {
        let at = primary.start;
        primary.start -= text
            .chars_at(at)
            .reversed()
            .take_while(|c| !stopped() && words.contains(*c))
            .map(char::len_utf8)
            .sum::<usize>();
        primary.end += text
            .chars_at(at)
            .take_while(|c| !stopped() && words.contains(*c))
            .map(char::len_utf8)
            .sum::<usize>();
        if stopped() || primary.is_empty() {
            return None;
        }
        if !all {
            return Some(vec![(primary, false)]);
        }
    }
    if primary.len() == text.len() {
        return all.then(|| vec![(primary, false)]);
    }
    if all {
        selections.clear();
        scan(text, 0..text.len(), &primary, None, cancelled, |range| {
            selections.push((range, false));
            selections.len() > engine::MAX_SELECTIONS
        });
        if stopped() {
            return None;
        }
        if let Some(ix) = selections.iter().position(|(range, _)| *range == primary) {
            selections.swap(0, ix);
        }
        return Some(selections);
    }
    // A non-overlapping match must fit entirely on one side.
    if primary.len() > primary.start.max(text.len() - primary.end)
        || selections.iter().skip(1).any(|(r, _)| {
            r.len() != primary.len() || !same_text(text, &primary, r.start, cancelled)
        })
    {
        return None;
    }
    // When every character is a word character we only need the two
    // neighbours, including those beyond a scan window.
    let whole = word_edges(text, &primary, words)
        && text
            .slice(primary.clone())
            .chunks()
            .all(|part| !stopped() && part.chars().all(|c| words.contains(c)));
    // Kit returns the secondary selections in document order. All have
    // the same byte length here, so their end offsets are sorted too.
    let secondary = &selections[1..];
    for span in [primary.end..text.len(), 0..primary.start] {
        let mut next = None;
        scan(
            text,
            span,
            &primary,
            whole.then_some(words),
            cancelled,
            |r| {
                let i = secondary.partition_point(|(s, _)| s.end <= r.start);
                if secondary.get(i).is_some_and(|(s, _)| s.start < r.end) {
                    return false;
                }
                next = Some(r);
                true
            },
        );
        if let Some(range) = next {
            selections.insert(0, (range, false));
            return Some(selections);
        }
    }
    None
}

pub(super) struct Pending {
    pub(super) selections: Selections,
    queue: VecDeque<bool>,
    cancelled: Arc<AtomicBool>,
    _task: Task<()>,
    _blur: Subscription,
}

impl Drop for Pending {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
}

impl Workspace {
    pub(crate) fn occurrences(&mut self, all: bool, w: &mut Window, cx: &mut Cx) {
        if self.composing(cx) {
            return;
        }
        let tab = &mut self.tabs[self.layout.active];
        // An older comment edit must not race this selection change.
        tab.commands.cancel_comments();
        let words = WordRules::for_language(tab.syntax());
        let editor = tab.editor.read(cx);
        let selections = editor.selections();
        if editor.text().len() <= FOREGROUND {
            let result = select(
                editor.text(),
                selections,
                words,
                all,
                &AtomicBool::new(false),
            );
            return self.apply_occurrences(result, cx);
        }
        // Repeated keys must start from the selection produced by the
        // preceding command, including Kit's merging of adjacent ranges.
        tab.commands.observe(tab.revision, editor);
        if let Some(pending) = &mut tab.commands.occurrences
            && pending.selections == selections
        {
            pending.queue.push_back(all);
            return;
        }
        let (id, rev) = (tab.id, tab.revision);
        let text = editor.text().clone();
        let focus = tab.editor.focus_handle(cx);
        let blur = cx.on_blur(&focus, w, move |s, _, _| {
            if let Some(tab) = s.tabs.iter_mut().find(|t| t.id == id) {
                tab.commands.cancel_occurrences();
            }
        });
        let cancelled = Arc::new(AtomicBool::new(false));
        let token = cancelled.clone();
        let source = selections.clone();
        let task = cx.spawn_in(w, async move |weak, cx| {
            let stop = token.clone();
            let result = cx
                .background_spawn(async move { select(&text, source, words, all, &stop) })
                .await;
            let _ = weak.update_in(cx, |s, w, cx| {
                let Some(tab) = s.tabs.iter_mut().find(|t| t.id == id) else {
                    return;
                };
                let Some(mut job) = tab
                    .commands
                    .occurrences
                    .take_if(|j| Arc::ptr_eq(&token, &j.cancelled))
                else {
                    return;
                };
                if tab.revision != rev
                    || WordRules::for_language(tab.syntax()) != words
                    || tab.editor.read(cx).selections() != job.selections
                    || !focus.is_focused(w)
                    || s.tabs
                        .get(s.layout.active)
                        .is_none_or(|active| active.id != id)
                    || s.composing(cx)
                {
                    return;
                }
                s.apply_occurrences(result, cx);
                // Repeating a command on the unchanged selection gives the
                // same answer. In particular, don't re-scan a long document
                // for every queued key after the last hit or a limit error.
                if !job.queue.is_empty()
                    && job.selections.first().is_some_and(|(primary, _)| {
                        s.tabs[s.layout.active].editor.read(cx).selected_range() == *primary
                    })
                {
                    while job.queue.front() == Some(&all) {
                        job.queue.pop_front();
                    }
                }
                if let Some(next) = job.queue.pop_front() {
                    s.occurrences(next, w, cx);
                    if let Some(pending) = &mut s.tabs[s.layout.active].commands.occurrences {
                        pending.queue = std::mem::take(&mut job.queue);
                    }
                }
            });
        });
        tab.commands.occurrences = Some(Pending {
            selections,
            queue: VecDeque::new(),
            cancelled,
            _task: task,
            _blur: blur,
        });
    }

    fn apply_occurrences(&mut self, result: Option<Selections>, cx: &mut Cx) {
        let Some(selections) = result else {
            return;
        };
        if selections.len() > engine::MAX_SELECTIONS {
            return self.warn(
                self.tr("最多同时选择 1024 处。", "Select up to 1024 matches.")
                    .into(),
                cx,
            );
        }
        self.tabs[self.layout.active]
            .editor
            .update(cx, |s, cx| s.set_selections(selections, cx));
    }
}

#[cfg(test)]
mod tests {
    use super::{AtomicBool, Ordering, Rope, WINDOW, WordRules, engine, scan, select};
    use core::prelude::v1::test;

    #[test]
    fn windows_match_the_contiguous_non_overlapping_reference() {
        for needle in ["🙂中".to_owned(), "aba".into(), "中".repeat(WINDOW)] {
            let text = format!("{}{needle}{needle}ba {needle}", ".".repeat(WINDOW - 2));
            let rope = Rope::from(text.as_str());
            let mut actual = vec![];
            let at = WINDOW - 2;
            scan(
                &rope,
                0..rope.len(),
                &(at..at + needle.len()),
                None,
                &AtomicBool::new(false),
                |r| {
                    actual.push(r);
                    false
                },
            );
            let expected = text
                .match_indices(needle.as_str())
                .map(|(i, _)| i..i + needle.len())
                .collect::<Vec<_>>();
            assert_eq!(actual, expected);
        }
    }

    #[test]
    fn long_selections_keep_word_boundaries_and_stop_between_matches() {
        let needle = "中".repeat(WINDOW / 3 + 1);
        let text = Rope::from(format!("{needle} ${needle} {needle}"));
        let source = 0..needle.len();
        let stop = AtomicBool::new(false);
        let first = (source.clone(), true);
        let pair = select(
            &text,
            vec![first.clone()],
            WordRules::JavaScript,
            false,
            &stop,
        )
        .unwrap();
        assert_eq!(
            pair,
            [(text.len() - needle.len()..text.len(), false), first]
        );
        let mut hits = Vec::new();
        scan(&text, 0..text.len(), &source, None, &stop, |r| {
            hits.push(r);
            stop.store(true, Ordering::Relaxed);
            false
        });
        assert_eq!(hits, vec![source.clone()]);
        assert!(
            select(
                &text,
                vec![(source, false)],
                WordRules::Standard,
                true,
                &stop
            )
            .is_none()
        );
    }

    #[test]
    fn next_uses_real_neighbours_across_windows_and_wraps() {
        let text = format!("foo{}foo$foo foo", ".".repeat(WINDOW - 3));
        let rope = Rope::from(text.as_str());
        let run = |ranges| {
            select(
                &rope,
                ranges,
                WordRules::JavaScript,
                false,
                &AtomicBool::new(false),
            )
        };
        let first = (0..3, true);
        let last = (text.len() - 3..text.len(), false);
        let pair = run(vec![first.clone()]).unwrap();
        assert_eq!(pair, [last.clone(), first]);
        assert!(run(pair).is_none());
        assert_eq!(run(vec![last.clone()]).unwrap(), [(0..3, false), last]);
    }

    #[test]
    fn select_all_is_exact_and_preserves_the_active_occurrence() {
        let text = Rope::from("ﬁ fi FI fi");
        let stop = AtomicBool::new(false);
        let result = select(
            &text,
            vec![(10..12, false)],
            WordRules::Standard,
            true,
            &stop,
        );
        assert_eq!(result.unwrap(), [(10..12, false), (4..6, false)]);
        let dense = Rope::from("a ".repeat(engine::MAX_SELECTIONS + 5));
        let result = select(
            &dense,
            vec![(0..1, false)],
            WordRules::Standard,
            true,
            &stop,
        );
        assert_eq!(result.unwrap().len(), engine::MAX_SELECTIONS + 1);
    }
}
