use std::num::NonZeroU32;

// The place of a value in a `RareSlots`, which the value's owner keeps in
// place of the value.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct RareSlot(NonZeroU32);

impl RareSlot {
    // The slot that `bits`, from `Self::bits`, names; `None` for zero.
    #[inline]
    pub(crate) fn from_bits(bits: u32) -> Option<Self> {
        NonZeroU32::new(bits).map(Self)
    }

    // The slot as a nonzero word, for an owner that packs it.
    #[inline]
    pub(crate) fn bits(self) -> u32 {
        self.0.get()
    }

    #[inline]
    fn index(self) -> usize {
        (self.0.get() - 1) as usize
    }
}

// Values that few owners hold, each at the slot its owner keeps: a read
// indexes an array, so its cost depends on no address and no hash.
pub(crate) struct RareSlots<T> {
    entries: Vec<Option<T>>,
    free: Vec<u32>,
}

impl<T> RareSlots<T> {
    pub(crate) const fn new() -> Self {
        Self {
            entries: Vec::new(),
            free: Vec::new(),
        }
    }

    pub(crate) fn insert(&mut self, value: T) -> RareSlot {
        if let Some(index) = self.free.pop() {
            self.entries[index as usize] = Some(value);
            return Self::slot_of(index);
        }
        let index = u32::try_from(self.entries.len()).expect("rare slots fit in u32");
        self.entries.push(Some(value));
        Self::slot_of(index)
    }

    #[inline]
    pub(crate) fn entry(&self, slot: RareSlot) -> Option<&T> {
        self.entries.get(slot.index()).and_then(Option::as_ref)
    }

    #[inline]
    pub(crate) fn entry_mut(&mut self, slot: RareSlot) -> Option<&mut T> {
        self.entries.get_mut(slot.index()).and_then(Option::as_mut)
    }

    // Takes the value out of `slot`, which a later `insert` reuses; the
    // caller drops the value after its borrow of the slots ends.
    pub(crate) fn remove(&mut self, slot: RareSlot) -> Option<T> {
        let value = self.entries.get_mut(slot.index())?.take()?;
        self.free.push(slot.0.get() - 1);
        Some(value)
    }

    fn slot_of(index: u32) -> RareSlot {
        RareSlot(
            index
                .checked_add(1)
                .and_then(NonZeroU32::new)
                .expect("a rare slot below u32::MAX"),
        )
    }
}
