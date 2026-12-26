use std::ops::Range;

use super::RunDrawCall;

// Records that joined a draw laid before others, and the next of that draw's.
struct Moved {
    records: Range<u32>,
    next: Option<usize>,
}

// The moved records of one draw: the first and the last of them, and how
// many records they are.
#[derive(Clone)]
struct Chain {
    first: usize,
    last: usize,
    records: u32,
}

/// The order in which the buffer holds an arena chunk's records. The chunk's
/// tables keep them in the order of their arrival. A draw takes one range of
/// instances, so the records that joined an older draw go next to its others
/// as the tables are copied.
#[derive(Default)]
pub(super) struct RecordOrder {
    // The records that joined an older draw since the chunk's last cut, and
    // the chain of each draw through them.
    moved: Vec<Moved>,
    chains: Vec<Option<Chain>>,
    // The ranges of the tables in the buffer's order, up to the last cut.
    ranges: Vec<Range<u32>>,
    // The first record since the last cut.
    window: u32,
}

impl RecordOrder {
    pub(super) fn clear(&mut self) {
        self.moved.clear();
        self.chains.clear();
        self.ranges.clear();
        self.window = 0;
    }

    // The first record since the last cut.
    pub(super) fn window(&self) -> u32 {
        self.window
    }

    // The ranges of the tables in the buffer's order. One range holds them
    // all while no record moved.
    pub(super) fn ranges(&self) -> &[Range<u32>] {
        &self.ranges
    }

    // Moves `records`, the last that arrived, to the end of the draw at
    // `draw`.
    pub(super) fn join(&mut self, draw: usize, records: Range<u32>) {
        let count = records.end - records.start;
        let at = self.moved.len();
        if self.chains.len() <= draw {
            self.chains.resize(draw + 1, None);
        }
        match &mut self.chains[draw] {
            Some(chain) => {
                chain.records += count;
                let last = &mut self.moved[chain.last];
                if last.records.end == records.start {
                    last.records.end = records.end;
                    return;
                }
                last.next = Some(at);
                chain.last = at;
            }
            none => {
                *none = Some(Chain {
                    first: at,
                    last: at,
                    records: count,
                });
            }
        }
        self.moved.push(Moved {
            records,
            next: None,
        });
    }

    // Whether records since the last cut joined an older draw.
    pub(super) fn moves(&self) -> bool {
        !self.moved.is_empty()
    }

    // Gives `draws`, those since the last cut, the ranges at which the buffer
    // holds their records. `end` is the count of the chunk's records. Where
    // records moved, hands `laid` each stretch of them and its place in the
    // buffer.
    pub(super) fn cut(
        &mut self,
        draws: &mut [RunDrawCall],
        end: u32,
        laid: &mut dyn FnMut(Range<u32>, u32),
    ) {
        let mut place = std::mem::replace(&mut self.window, end);
        if !self.moves() {
            push(&mut self.ranges, place..end);
            return;
        }
        for (index, draw) in draws.iter_mut().enumerate() {
            let chain = self.chains.get_mut(index).and_then(Option::take);
            let Range { start, end } = draw.records;
            let moved = chain.as_ref().map_or(0, |chain| chain.records);
            draw.records = place..place + (end - start);
            let mut lay = |records: Range<u32>| {
                laid(records.clone(), place);
                place += records.end - records.start;
                push(&mut self.ranges, records);
            };
            lay(start..end - moved);
            let mut next = chain.map(|chain| chain.first);
            while let Some(at) = next {
                next = self.moved[at].next;
                lay(self.moved[at].records.clone());
            }
        }
        self.moved.clear();
    }

    // Notes that the tables now hold their records in the buffer's order.
    pub(super) fn settle(&mut self) {
        self.ranges.clear();
        push(&mut self.ranges, 0..self.window);
    }
}

// Adds `range` to `ranges`, as a part of the last one where it goes on from it.
pub(super) fn push(ranges: &mut Vec<Range<u32>>, range: Range<u32>) {
    if let Some(last) = ranges.last_mut()
        && last.end == range.start
    {
        last.end = range.end;
    } else {
        ranges.push(range);
    }
}

// `rows`, a table of the chunk, in the order of `ranges`.
pub(super) fn laid<T: Copy>(ranges: &[Range<u32>], rows: &[T]) -> Vec<T> {
    let mut laid = Vec::with_capacity(rows.len());
    for range in ranges {
        laid.extend_from_slice(&rows[range.start as usize..range.end as usize]);
    }
    laid
}
