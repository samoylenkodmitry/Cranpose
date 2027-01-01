//! The division of a file into parts, and the set of the parts that are here.

// The size of a file and of its parts. Only the last part can be shorter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::player) struct PartGrid {
    pub(in crate::player) size: u64,
    pub(in crate::player) part_bytes: u64,
}

impl PartGrid {
    pub(in crate::player) fn new(size: u64, part_bytes: u64) -> Self {
        Self {
            size,
            part_bytes: part_bytes.max(1),
        }
    }

    pub(in crate::player) fn parts(self) -> u64 {
        self.size.div_ceil(self.part_bytes)
    }

    pub(in crate::player) fn part_at(self, offset: u64) -> u64 {
        offset / self.part_bytes
    }

    pub(in crate::player) fn start(self, part: u64) -> u64 {
        part.saturating_mul(self.part_bytes)
    }

    pub(in crate::player) fn len_of(self, part: u64) -> u64 {
        self.size
            .saturating_sub(self.start(part))
            .min(self.part_bytes)
    }
}

// The numbers of the parts of one file that are here.
#[derive(Clone, Debug)]
pub(in crate::player) struct PartSet {
    words: Vec<u64>,
    grid: PartGrid,
    bytes: u64,
}

impl PartSet {
    pub(in crate::player) fn empty(grid: PartGrid) -> Self {
        let words = usize::try_from(grid.parts().div_ceil(64)).unwrap_or(0);
        Self {
            words: vec![0; words],
            grid,
            bytes: 0,
        }
    }

    pub(in crate::player) fn grid(&self) -> PartGrid {
        self.grid
    }

    // The bytes of the parts in the set.
    pub(in crate::player) fn bytes(&self) -> u64 {
        self.bytes
    }

    pub(in crate::player) fn is_full(&self) -> bool {
        self.bytes == self.grid.size
    }

    pub(in crate::player) fn contains(&self, part: u64) -> bool {
        self.word(part)
            .is_some_and(|(at, bit)| self.words[at] & bit != 0)
    }

    pub(in crate::player) fn insert(&mut self, part: u64) {
        if let Some((at, bit)) = self.word(part)
            && self.words[at] & bit == 0
        {
            self.words[at] |= bit;
            self.bytes += self.grid.len_of(part);
        }
    }

    // The parts of the file that are not in the set, in their order.
    pub(in crate::player) fn missing(&self) -> impl Iterator<Item = u64> {
        let parts = self.grid.parts();
        self.words
            .iter()
            .zip(0_u64..)
            .filter(|(word, _)| **word != u64::MAX)
            .flat_map(move |(word, at)| {
                (0..64)
                    .filter(move |bit| word >> bit & 1 == 0)
                    .map(move |bit| at * 64 + bit)
            })
            .take_while(move |part| *part < parts)
    }

    fn word(&self, part: u64) -> Option<(usize, u64)> {
        if part >= self.grid.parts() {
            return None;
        }
        Some((usize::try_from(part / 64).ok()?, 1 << (part % 64)))
    }
}
