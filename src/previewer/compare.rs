//! Line alignment shared by every comparison source. The display model has
//! immutable text and ranges, not an editor or another editable document.
use similar::{DiffTag, TextDiff};
use std::{ops::Range, time::Duration};

const MAX_LINES: usize = 200_000;
const DISPLAY_SEGMENT: usize = 2048;

pub(super) struct Cell {
    pub number: Option<usize>,
    pub span: Range<usize>,
}

pub(super) struct Row {
    pub changed: bool,
    pub left: Option<Cell>,
    pub right: Option<Cell>,
}

pub(super) struct Comparison {
    pub old: String,
    pub new: String,
    pub rows: Vec<Row>,
    pub hunks: Vec<usize>,
}

struct Segments<'a> {
    value: &'a str,
    offset: usize,
    number: Option<usize>,
}

impl<'a> Segments<'a> {
    fn next(&mut self) -> Option<Cell> {
        if self.value.is_empty() {
            return None;
        }
        let end = self
            .value
            .floor_char_boundary(self.value.len().min(DISPLAY_SEGMENT));
        let span = self.offset..self.offset + end;
        self.offset += end;
        self.value = &self.value[end..];
        Some(Cell {
            number: self.number.take(),
            span,
        })
    }
}

// TextDiff::diff_lines partitions the input. Accumulating lengths avoids
// pointer arithmetic and gives byte ranges that survive moving the strings.
fn segments<'a>(lines: &[&'a str], ix: Option<usize>, offset: usize) -> Segments<'a> {
    Segments {
        value: ix.map_or("", |i| lines[i]),
        offset,
        number: ix.map(|n| n + 1),
    }
}

impl Comparison {
    pub fn build(old: String, new: String) -> Result<Self, String> {
        const LIMIT: &str =
            "对比上限为每份 10 MiB、20 万行 / Compare up to 10 MiB and 200,000 lines per side";
        if old.len() > super::MAX_DIFF_BYTES || new.len() > super::MAX_DIFF_BYTES {
            return Err(LIMIT.into());
        }
        // Similar also splits lone CR, unlike str::lines(). Count and diff
        // the same logical lines, including in previously restored drafts.
        let old = crate::storage::normalize_lines(old);
        let new = crate::storage::normalize_lines(new);
        if [&old, &new]
            .iter()
            .any(|text| text.lines().take(MAX_LINES + 1).count() > MAX_LINES)
        {
            return Err(LIMIT.into());
        }
        let diff = TextDiff::configure()
            .timeout(Duration::from_millis(800))
            .diff_lines(&old, &new);
        let (mut left_offset, mut right_offset) = (0, 0);
        let mut rows = Vec::new();
        let mut hunks = Vec::new();
        let mut in_hunk = false;
        for op in diff.ops() {
            let changed = op.tag() != DiffTag::Equal;
            if changed && !in_hunk {
                hunks.push(rows.len());
            }
            in_hunk = changed;
            let (mut left, mut right) = (op.old_range(), op.new_range());
            while !left.is_empty() || !right.is_empty() {
                let mut a = segments(diff.old_slices(), left.next(), left_offset);
                let mut b = segments(diff.new_slices(), right.next(), right_offset);
                while !a.value.is_empty() || !b.value.is_empty() {
                    rows.push(Row {
                        changed,
                        left: a.next(),
                        right: b.next(),
                    });
                }
                left_offset = a.offset;
                right_offset = b.offset;
            }
        }
        Ok(Self {
            old,
            new,
            rows,
            hunks,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changed_rows_align_through_inserts_deletes_and_blank_lines() {
        let old = "one\n\nthree\nfour\n";
        let new = "one\ninserted\nother\n\nthree\n";
        let model = Comparison::build(old.into(), new.into()).unwrap();
        assert_eq!(model.hunks, vec![1, 5]);
        assert!(model.rows[1].left.is_none());
        assert!(model.rows[5].right.is_none());
        let blank = &model.rows[3];
        assert_eq!(blank.left.as_ref().unwrap().number, Some(2));
        assert_eq!(blank.right.as_ref().unwrap().number, Some(4));
        assert!(!blank.changed);
    }

    #[test]
    fn handles_missing_newlines_and_single_long_lines_without_truncation() {
        let old = "日志🙂".repeat(1500);
        let new = format!("{old}\n");
        let model = Comparison::build(old.clone(), new.clone()).unwrap();
        assert_eq!(model.hunks, [0]);
        let segments = model.rows.iter().filter_map(|r| r.left.as_ref());
        let recovered: String = segments.map(|c| &model.old[c.span.clone()]).collect();
        assert_eq!(recovered, old);
        assert!(model.rows.len() > 1);
        assert_eq!(model.rows[1].left.as_ref().unwrap().number, None);
        let same = Comparison::build(new.clone(), new).unwrap();
        assert!(same.hunks.is_empty());
    }

    #[test]
    fn compares_empty_inputs_and_bounds_dense_work() {
        assert!(
            Comparison::build(String::new(), String::new())
                .unwrap()
                .rows
                .is_empty()
        );
        assert_eq!(
            Comparison::build(String::new(), "a".into()).unwrap().hunks,
            [0]
        );
        assert!(Comparison::build("\n".repeat(MAX_LINES + 1), String::new()).is_err());
    }

    #[test]
    fn line_budget_and_alignment_include_standalone_carriage_returns() {
        let dense = "x\r".repeat(MAX_LINES) + "hit";
        assert!(Comparison::build(String::new(), dense.clone()).is_err());
        assert!(Comparison::build(dense, String::new()).is_err());
        let same = Comparison::build("a\rb\r\nc".into(), "a\nb\nc".into()).unwrap();
        assert!(same.hunks.is_empty());
        assert_eq!(same.rows.len(), 3);
    }
}
