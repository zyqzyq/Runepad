//! Map the two boundaries of each selection while building an edit.
//! Keep only the offsets requested by the editor, not an entry per change.
use std::ops::Range;

struct Boundary {
    offset: usize,
    right: bool,
    index: usize,
}

pub(in crate::search) struct Map {
    pending: Vec<Boundary>,
    mapped: Vec<usize>,
    source: usize,
    output: usize,
}

impl Map {
    pub(in crate::search) fn new(selections: &[(Range<usize>, bool)], caret_after: bool) -> Self {
        let mut pending = Vec::with_capacity(2 * selections.len());
        for (i, (range, _)) in selections.iter().enumerate() {
            pending.push(Boundary {
                offset: range.start,
                right: !range.is_empty() || caret_after,
                index: 2 * i,
            });
            pending.push(Boundary {
                offset: range.end,
                right: range.is_empty() && caret_after,
                index: 2 * i + 1,
            });
        }
        pending.sort_unstable_by_key(|b| std::cmp::Reverse(b.offset));
        Self {
            mapped: vec![0; pending.len()],
            pending,
            source: 0,
            output: 0,
        }
    }

    pub(in crate::search) fn track(&mut self, original: Range<usize>, edited: Range<usize>) {
        while let Some(b) = self.pending.last() {
            if b.offset > original.end {
                break;
            }
            self.mapped[b.index] = if b.offset < original.start {
                self.output + (b.offset - self.source)
            } else if original.is_empty() {
                if b.right { edited.end } else { edited.start }
            } else if b.offset == original.end || (b.offset > original.start && b.right) {
                edited.end
            } else {
                edited.start
            };
            self.pending.pop();
        }
        self.source = original.end;
        self.output = edited.end;
    }

    pub(in crate::search) fn finish(mut self, selections: &mut [(Range<usize>, bool)]) {
        for b in self.pending {
            self.mapped[b.index] = self.output + (b.offset - self.source);
        }
        for ((r, reversed), &[a, b]) in selections.iter_mut().zip(self.mapped.as_chunks::<2>().0) {
            *r = a.min(b)..a.max(b);
            *reversed = a != b && (*reversed ^ (a > b));
        }
    }
}

#[test]
fn maps_direction_and_cursor_with_insertions_and_overlapping_endpoints() {
    let mut ranges = [
        (1..3, false),
        (2..2, false),
        (0..5, true),
        (6..9, false),
        (7..7, false),
    ];
    let mut map = Map::new(&ranges, false);
    map.track(0..5, 0..2);
    map.track(7..7, 4..8);
    map.finish(&mut ranges);
    assert_eq!(
        ranges,
        [
            (0..2, true),
            (0..0, false),
            (0..2, true),
            (3..10, false),
            (4..4, false)
        ]
    );
}
