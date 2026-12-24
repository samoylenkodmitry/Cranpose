// The slots that show, in their order, and the place in it that the running
// pass has reached.

use super::SlotId;

#[derive(Debug, Default)]
pub(super) struct ActiveSlots {
    order: Vec<SlotId>,
    cursor: usize,
}

impl ActiveSlots {
    pub(super) fn as_slice(&self) -> &[SlotId] {
        &self.order
    }

    pub(super) fn cursor(&self) -> usize {
        self.cursor
    }

    pub(super) fn move_cursor(&mut self, cursor: usize) {
        self.cursor = cursor.min(self.order.len());
    }

    pub(super) fn is_at_cursor(&self, slot: SlotId) -> bool {
        self.order.get(self.cursor) == Some(&slot)
    }

    pub(super) fn step(&mut self) {
        self.cursor += 1;
    }

    pub(super) fn position(&self, slot: SlotId) -> Option<usize> {
        self.order.iter().position(|&active| active == slot)
    }

    // Puts `slot` at the cursor and steps past it. A slot that the pass has
    // passed keeps its place.
    pub(super) fn place(&mut self, slot: SlotId) {
        match self.position(slot) {
            Some(position) if position < self.cursor => return,
            Some(position) => self.order[self.cursor..=position].rotate_right(1),
            None => self.order.insert(self.cursor.min(self.order.len()), slot),
        }
        self.step();
    }

    pub(super) fn remove(&mut self, slot: SlotId) -> bool {
        let Some(position) = self.position(slot) else {
            return false;
        };
        self.order.remove(position);
        if position < self.cursor {
            self.cursor -= 1;
        }
        true
    }

    // Keeps the slots from the cursor on that `stays` accepts and closes the
    // gaps in one walk. The running pass uses the slots before the cursor.
    pub(super) fn retain_rest(&mut self, mut stays: impl FnMut(SlotId) -> bool) {
        let rest = self.order.get_mut(self.cursor..).unwrap_or_default();
        let mut kept = 0;
        for position in 0..rest.len() {
            let slot = rest[position];
            if stays(slot) {
                rest[kept] = slot;
                kept += 1;
            }
        }
        self.order.truncate(self.cursor + kept);
    }

    pub(super) fn pop_past(&mut self, len: usize) -> Option<SlotId> {
        if self.order.len() > len {
            self.order.pop()
        } else {
            None
        }
    }

    pub(super) fn extend(&mut self, slots: impl IntoIterator<Item = SlotId>) {
        self.order.extend(slots);
    }
}
