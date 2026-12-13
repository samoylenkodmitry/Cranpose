// Values kept for reuse, at most `N`, most used first. A hit moves one step
// toward the front, so the values in use stay among the first compared
// without the whole list moving on every hit; a new value goes first and the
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

    // Where in the order the kept value `matches` accepts is.
    fn position(&self, matches: impl Fn(&T) -> bool) -> Option<usize> {
        self.order[..self.slots.len()]
            .iter()
            .position(|&slot| matches(&self.slots[usize::from(slot)]))
    }

    // The kept value `matches` accepts.
    pub(crate) fn find(&mut self, matches: impl Fn(&T) -> bool) -> Option<&T> {
        let index = self.position(matches)?;
        let to = index.saturating_sub(1);
        self.order.swap(index, to);
        Some(&self.slots[usize::from(self.order[to])])
    }

    // The kept value `matches` accepts, left where it is.
    pub(crate) fn peek(&self, matches: impl Fn(&T) -> bool) -> Option<&T> {
        let index = self.position(matches)?;
        Some(&self.slots[usize::from(self.order[index])])
    }

    // Keeps `value` first, in the slot of the last kept one when the list is
    // full.
    pub(crate) fn keep(&mut self, value: T) -> &T {
        let kept = self.slots.len();
        let slot = if kept < N {
            self.slots.push(value);
            kept
        } else {
            let slot = usize::from(self.order[N - 1]);
            self.slots[slot] = value;
            slot
        };
        let moved = self.slots.len() - 1;
        self.order.copy_within(..moved, 1);
        self.order[0] = u8::try_from(slot).expect("a slot index fits in a byte");
        &self.slots[slot]
    }
}
