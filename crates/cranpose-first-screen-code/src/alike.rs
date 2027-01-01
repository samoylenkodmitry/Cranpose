//! An order of texts in which alike ones are neighbors.
//!
//! Two texts are alike when they hold the same runs of four bytes. The texts
//! stand in two halves first. Pairs of texts change their halves while that
//! brings the same runs together. Each half is split the same way then. LLVM
//! orders the functions of a phone's app by this method
//! (`BalancedPartitioning.cpp`). The blocks of the order then move beside the
//! ones they share the most with.

use std::{iter, mem, thread};

use crate::neighbors::Shared;

// How often the texts of a split change halves at most.
const ROUNDS: usize = 60;

// One text of this many sits a round out. Without that two halves with a copy
// of each text would only swap their copies.
const SITS_OUT: usize = 10;

// The most bits of the hash of a run. Runs share a number where their hashes
// do. A few false meetings do no harm.
const MOST_BITS: u32 = 24;

// The bytes of a block at least. gzip looks back on four of them.
const BLOCK: usize = 8 * 1024;

// How many texts of each half hold a run.
type Held = [u32; 2];

/// The runs of bytes that texts share.
pub(crate) struct Runs<'a> {
    calls: &'a [usize],
    // How long each text is.
    sizes: Vec<usize>,
    // The numbers of the runs that each text shares with others.
    of: Vec<Vec<u32>>,
    // How many numbers there are.
    count: usize,
    // How much a half saves that holds a run in `n` texts, for each `n`.
    saved: Vec<f32>,
}

impl<'a> Runs<'a> {
    /// The runs of `texts`. `calls` tells how often each text is named.
    pub(crate) fn read(texts: &[&[u8]], calls: &'a [usize]) -> Self {
        let sizes: Vec<usize> = texts.iter().map(|text| text.len()).collect();
        let bytes: usize = sizes.iter().sum();
        let bits = (bytes * 2).next_power_of_two().ilog2().min(MOST_BITS);
        let mut of: Vec<Vec<u32>> = texts.iter().map(|text| hashes(text, bits)).collect();
        let mut texts_with = vec![0usize; 1 << bits];
        for &hash in of.iter().flatten() {
            texts_with[hash as usize] += 1;
        }
        // A run of one text says nothing about another one, and a run of most
        // texts sets none of them apart.
        let shared = 2..=texts.len() / 2;
        let mut count = 0;
        let numbers: Vec<Option<u32>> = texts_with
            .iter()
            .map(|with| {
                shared.contains(with).then(|| {
                    count += 1;
                    count - 1
                })
            })
            .collect();
        for runs in &mut of {
            *runs = runs
                .iter()
                .filter_map(|&hash| numbers[hash as usize])
                .collect();
        }
        Self {
            calls,
            sizes,
            of,
            count: count as usize,
            saved: (0..=texts.len())
                .map(|texts| texts as f32 * (texts as f32 + 1.0).log2())
                .collect(),
        }
    }

    /// The places of the texts in an order in which alike ones are neighbors,
    /// found by `threads` threads. The first halves depend on `start`. Each
    /// start leads to an order of its own, and always to the same one.
    pub(crate) fn order(&self, start: u32, threads: usize) -> Vec<usize> {
        let mut order: Vec<usize> = (0..self.of.len()).collect();
        if start > 0 {
            order.sort_by_key(|&text| mixed(text, start as usize));
        }
        self.split(&mut order, &mut self.nowhere(), threads);
        self.blocks_beside_alike_ones(&order)
    }

    fn blocks_beside_alike_ones(&self, order: &[usize]) -> Vec<usize> {
        let mut size = 0;
        let blocks: Vec<&[usize]> = order
            .chunk_by(|&text, _| {
                size += self.sizes[text];
                let goes_on = size < BLOCK;
                size *= usize::from(goes_on);
                goes_on
            })
            .collect();
        let runs_of = |block: &&[usize]| {
            let mut runs: Vec<u32> = block
                .iter()
                .flat_map(|&text| &self.of[text])
                .copied()
                .collect();
            runs.sort_unstable();
            runs.dedup();
            runs
        };
        let runs: Vec<Vec<u32>> = blocks.iter().map(runs_of).collect();
        let places = Shared::read(&runs, self.count).order();
        places
            .into_iter()
            .flat_map(|place| blocks[place])
            .copied()
            .collect()
    }

    fn nowhere(&self) -> Vec<Held> {
        vec![[0; 2]; self.count]
    }

    fn split(&self, texts: &mut [usize], held: &mut [Held], threads: usize) {
        if texts.len() < 2 {
            return;
        }
        let mut half = texts.len() / 2;
        let (one, other) = texts.split_at_mut(half);
        self.gather(one, other, held);
        // The half that is named more often goes first, where numbers are short.
        let calls = |half: &[usize]| half.iter().map(|&text| self.calls[text]).sum::<usize>();
        if calls(one) < calls(other) {
            texts.rotate_left(half);
            half = texts.len() - half;
        }
        let (one, other) = texts.split_at_mut(half);
        if threads > 1 {
            thread::scope(|scope| {
                scope.spawn(|| self.split(one, &mut self.nowhere(), threads / 2));
                self.split(other, held, threads.div_ceil(2));
            });
        } else {
            self.split(one, held, 1);
            self.split(other, held, 1);
        }
    }

    // Swaps texts of the two halves while that brings the same runs together.
    fn gather(&self, one: &mut [usize], other: &mut [usize], held: &mut [Held]) {
        for run in iter::chain(&*one, &*other).flat_map(|&text| &self.of[text]) {
            held[*run as usize] = [0; 2];
        }
        for (half, texts) in [&*one, &*other].into_iter().enumerate() {
            for run in texts.iter().flat_map(|&text| &self.of[text]) {
                held[*run as usize][half] += 1;
            }
        }
        for round in 0..ROUNDS {
            let mut from_one = self.by_gain(one, 0, held);
            let mut from_other = self.by_gain(other, 1, held);
            let moves = |(_, text): &&mut (f32, usize)| !sits_out(*text, round);
            let pairs = iter::zip(
                from_one.iter_mut().filter(moves),
                from_other.iter_mut().filter(moves),
            );
            let mut swapped = false;
            for (one, other) in pairs.take_while(|(one, other)| one.0 + other.0 > 0.0) {
                self.move_text(one.1, 0, held);
                self.move_text(other.1, 1, held);
                mem::swap(one, other);
                swapped = true;
            }
            for (half, texts) in [(&mut *one, from_one), (&mut *other, from_other)] {
                for (place, (_, text)) in iter::zip(half, texts) {
                    *place = text;
                }
            }
            if !swapped {
                break;
            }
        }
    }

    // `texts` with what the two halves save when each leaves `half`, the most
    // first.
    fn by_gain(&self, texts: &[usize], half: usize, held: &[Held]) -> Vec<(f32, usize)> {
        let gain = |&text: &usize| {
            let gains = self.of[text].iter().map(|&run| {
                let held = held[run as usize];
                let (own, away) = (held[half] as usize, held[1 - half] as usize);
                if own + away < 2 {
                    return 0.0;
                }
                self.saved[own - 1] + self.saved[away + 1] - self.saved[own] - self.saved[away]
            });
            (gains.sum(), text)
        };
        let mut texts: Vec<(f32, usize)> = texts.iter().map(gain).collect();
        texts.sort_unstable_by(|one, other| other.0.total_cmp(&one.0).then(one.1.cmp(&other.1)));
        texts
    }

    fn move_text(&self, text: usize, half: usize, held: &mut [Held]) {
        for &run in &self.of[text] {
            let held = &mut held[run as usize];
            held[half] -= 1;
            held[1 - half] += 1;
        }
    }
}

fn sits_out(text: usize, round: usize) -> bool {
    mixed(text, round).is_multiple_of(SITS_OUT)
}

fn mixed(text: usize, with: usize) -> usize {
    (text ^ with.wrapping_mul(0x9E37_79B1)).wrapping_mul(0x85EB_CA6B) >> 16
}

// The hash of each run of four bytes in `text`, once, in `bits` bits.
fn hashes(text: &[u8], bits: u32) -> Vec<u32> {
    let hash = |&run: &[u8; 4]| u32::from_le_bytes(run).wrapping_mul(0x9E37_79B1) >> (32 - bits);
    let mut hashes: Vec<u32> = text.array_windows().map(hash).collect();
    hashes.sort_unstable();
    hashes.dedup();
    hashes
}
