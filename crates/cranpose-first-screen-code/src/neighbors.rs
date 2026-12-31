//! An order of blocks in which each follows the ones it shares the most with.
//!
//! gzip looks for text that it saw in the last 32 KB. A split into halves puts
//! alike texts into one half and says nothing about the texts that meet where
//! one half ends and the next one starts.

use std::iter;

// How much of what two blocks share counts, for a block right after the other
// one and for each block between them.
const NEAR: [f32; 3] = [1.0, 0.6, 0.3];

// How many blocks move together. A row of blocks in a good order stays one.
const ROWS: [usize; 10] = [1, 2, 3, 4, 6, 8, 12, 16, 24, 32];

// How many blocks a row passes at most. The halves of a large module stay
// together: other compressors look back on more than gzip does.
const FARTHEST: usize = 64;

// The least gain that moves a row. Smaller ones are errors of rounding.
const LEAST: f32 = 1.0;

// How often each row looks for a better place at most.
const ROUNDS: usize = 30;

/// How much each pair of blocks shares.
pub(crate) struct Shared {
    blocks: usize,
    of: Vec<f32>,
}

impl Shared {
    /// What `blocks` share, each given by the numbers of its runs, once each.
    /// All numbers are below `count`.
    pub(crate) fn read(blocks: &[Vec<u32>], count: usize) -> Self {
        let mut ends = vec![0usize; count + 1];
        for &run in blocks.iter().flatten() {
            ends[run as usize + 1] += 1;
        }
        for run in 0..count {
            ends[run + 1] += ends[run];
        }
        let mut holders = vec![0usize; ends[count]];
        for (block, runs) in blocks.iter().enumerate() {
            for &run in runs {
                let next = &mut ends[run as usize];
                holders[*next] = block;
                *next += 1;
            }
        }
        let side = blocks.len();
        let mut of = vec![0.0; side * side];
        let mut start = 0;
        for &end in &ends[..count] {
            let holders = &holders[start..end];
            start = end;
            // A run that few blocks hold says the most about them.
            let weight = (side as f32 / holders.len() as f32).log2();
            for (place, &one) in holders.iter().enumerate() {
                for &other in &holders[..place] {
                    of[one * side + other] += weight;
                    of[other * side + one] += weight;
                }
            }
        }
        Self { blocks: side, of }
    }

    /// The order of the blocks, found from the one they have.
    pub(crate) fn order(&self) -> Vec<usize> {
        let mut order: Vec<usize> = (0..self.blocks).collect();
        for _ in 0..ROUNDS {
            let mut moved = false;
            for count in ROWS.into_iter().take_while(|&count| count < self.blocks) {
                for place in 0..=self.blocks - count {
                    moved |= self.move_row(&mut order, place, count);
                }
            }
            if !moved {
                break;
            }
        }
        order
    }

    // Moves the `count` blocks at `place` to where they share the most with
    // their neighbors. Tells whether that is another place.
    fn move_row(&self, order: &mut [usize], place: usize, count: usize) -> bool {
        order[place..].rotate_left(count);
        let (others, row) = order.split_at(self.blocks - count);
        let mut best = (self.gain(others, row, place) + LEAST, place);
        for at in place.saturating_sub(FARTHEST)..=others.len().min(place + FARTHEST) {
            let gain = self.gain(others, row, at);
            if gain > best.0 {
                best = (gain, at);
            }
        }
        order[best.1..].rotate_right(count);
        best.1 != place
    }

    // How much more is shared once `row` stands at `at` in `others`.
    fn gain(&self, others: &[usize], row: &[usize], at: usize) -> f32 {
        let (before, after) = others.split_at(at);
        self.across(before, row, 0) + self.across(row, after, 0) - self.across(before, after, 0)
            + self.across(before, after, row.len())
    }

    // What `before` and `after` share with `between` blocks between them.
    fn across(&self, before: &[usize], after: &[usize], between: usize) -> f32 {
        let mut shared = 0.0;
        for (back, &one) in before.iter().rev().enumerate() {
            let Some(near) = NEAR.get(between + back..) else {
                break;
            };
            let with = &self.of[one * self.blocks..];
            shared += iter::zip(near, after)
                .map(|(near, &other)| near * with[other])
                .sum::<f32>();
        }
        shared
    }
}
