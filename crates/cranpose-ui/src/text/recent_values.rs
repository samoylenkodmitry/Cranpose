// Values kept for reuse, at most `N`, most used first. A hit swaps two
// positions without moving the list. A new value goes first and the
// last one goes. The values stay in their slots and `order` names the slots
// from the most used: a new value moves a byte for each kept value, never
// the values themselves.
pub(crate) struct RecentValues<T, const N: usize> {
    slots: Vec<T>,
    order: [u8; N],
}

impl<T, const N: usize> RecentValues<T, N> {
    pub(crate) const fn new() -> Self {
        const { assert!(N > 0 && N <= 256, "a slot index fits in a byte") };
        Self {
            slots: Vec::new(),
            order: [0; N],
        }
    }

    #[inline]
    pub(crate) fn get(&self, slot: u8) -> Option<&T> {
        self.slots.get(usize::from(slot))
    }

    // Where in the order the kept value `matches` accepts is.
    fn position(&self, matches: impl Fn(&T) -> bool) -> Option<usize> {
        self.order[..self.slots.len()]
            .iter()
            .position(|&slot| matches(&self.slots[usize::from(slot)]))
    }

    // A direct hint bypasses this order. A hit after a hint miss moves
    // halfway to the front so a rare search can protect a common style.
    pub(crate) fn find_after_hint_miss(&mut self, matches: impl Fn(&T) -> bool) -> Option<u8> {
        let index = self.position(matches)?;
        let to = index / 2;
        self.order.swap(index, to);
        Some(self.order[to])
    }

    // The kept value `matches` accepts.
    pub(crate) fn find(&mut self, matches: impl Fn(&T) -> bool) -> Option<&T> {
        let index = self.position(matches)?;
        let slot = self.order[index];
        if index > 0 {
            self.order.swap(index, index - 1);
        }
        Some(&self.slots[usize::from(slot)])
    }

    // Keeps `value` first, in the slot of the last kept one when the list is
    // full, returning its slot index.
    pub(crate) fn keep_slot(&mut self, value: T) -> u8 {
        let kept = self.slots.len();
        let slot = if kept < N {
            self.slots.push(value);
            kept
        } else {
            let slot = usize::from(self.order[N - 1]);
            self.slots[slot] = value;
            slot
        };
        let slot_u8 = u8::try_from(slot).expect("a slot index fits in a byte");
        let moved = self.slots.len() - 1;
        self.order.copy_within(..moved, 1);
        self.order[0] = slot_u8;
        slot_u8
    }

    // Keeps `value` first, in the slot of the last kept one when the list is
    // full.
    pub(crate) fn keep(&mut self, value: T) -> &T {
        let slot = self.keep_slot(value);
        &self.slots[usize::from(slot)]
    }
}
