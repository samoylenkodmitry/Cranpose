//! Which ancestors the dirty bubbles of one batch of commands passed.
//!
//! A bubble walks from a node to the root and marks every ancestor as having
//! a dirty descendant. It cannot stop at an ancestor that is marked already:
//! a scoped layout repass can leave a dirty node under a clean ancestor. Within
//! a batch no layout pass runs, so a walk may stop at an ancestor an earlier
//! walk of the batch passed with the same flags: that walk marked every
//! ancestor above it. A node that moves from one parent to another, or code the
//! batch runs, makes the batch forget what its walks passed. A node that
//! had no parent and gets one keeps them: every bubble from its subtree
//! passed it and stopped there, so one bubble with the flags they carried
//! goes on from its new parent.

use crate::{NodeId, collections::map::HashMap};

// The low bits of a pass hold the bubble's flags, the rest its round.
const FLAG_BITS: u32 = 3;
const FLAG_MASK: u32 = (1 << FLAG_BITS) - 1;
const MAX_ROUND: u32 = u32::MAX >> FLAG_BITS;

#[derive(Default)]
pub(crate) struct BubblePasses {
    // How many batches are open; walks note passes only inside one.
    open_batches: u32,
    round: u32,
    // Per low node index, the round of the last pass and the flags the
    // round's passes carried.
    passes: Vec<u32>,
    // Passes for nodes outside the dense low array.
    elsewhere: HashMap<NodeId, u32>,
}

impl BubblePasses {
    pub(crate) fn begin_batch(&mut self) {
        self.open_batches += 1;
        self.next_round();
    }

    pub(crate) fn end_batch(&mut self) {
        self.open_batches = self.open_batches.saturating_sub(1);
    }

    #[inline]
    pub(crate) fn is_idle(&self) -> bool {
        self.open_batches == 0
    }

    pub(crate) fn clear_dense(&mut self) {
        self.passes.clear();
        self.elsewhere.clear();
    }

    pub(crate) fn forget(&mut self) {
        if self.open_batches > 0 {
            self.next_round();
        }
    }

    fn next_round(&mut self) {
        if self.round >= MAX_ROUND {
            self.passes.fill(0);
            self.round = 0;
        }
        if !self.elsewhere.is_empty() {
            self.elsewhere.clear();
        }
        self.round += 1;
    }

    // The flags of the bubbles that passed the node at `index` in the
    // open round: 0 when none did.
    pub(crate) fn passed(&self, index: usize) -> u8 {
        self.decode_pass(self.passes.get(index).copied())
    }

    pub(crate) fn passed_elsewhere(&self, id: NodeId) -> u8 {
        self.decode_pass(self.elsewhere.get(&id).copied())
    }

    #[inline]
    fn decode_pass(&self, pass: Option<u32>) -> u8 {
        match pass {
            Some(pass) if self.open_batches > 0 && pass & !FLAG_MASK == self.round << FLAG_BITS => {
                (pass & FLAG_MASK) as u8
            }
            _ => 0,
        }
    }

    // Notes that a bubble carrying `flags` passed the node at `index`;
    // `true` when one carrying all of them passed it earlier in the round.
    pub(crate) fn note(&mut self, index: usize, flags: u8) -> bool {
        if self.open_batches == 0 {
            return false;
        }
        if index >= self.passes.len() {
            self.passes.resize(index + 1, 0);
        }
        let stamp = self.round << FLAG_BITS;
        Self::update_pass(&mut self.passes[index], stamp, flags)
    }

    pub(crate) fn note_elsewhere(&mut self, id: NodeId, flags: u8) -> bool {
        if self.open_batches == 0 {
            return false;
        }
        let stamp = self.round << FLAG_BITS;
        let pass = self.elsewhere.entry(id).or_insert(0);
        Self::update_pass(pass, stamp, flags)
    }

    #[inline]
    fn update_pass(pass: &mut u32, stamp: u32, flags: u8) -> bool {
        let flags = u32::from(flags) & FLAG_MASK;
        if *pass & !FLAG_MASK != stamp {
            *pass = stamp | flags;
            return false;
        }
        if *pass & flags == flags {
            return true;
        }
        *pass |= flags;
        false
    }
}
