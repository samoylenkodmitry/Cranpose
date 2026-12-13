use std::rc::Rc;

// The longest slice a pool keeps, and the most it keeps of one length.
const LONGEST: usize = 128;
const PER_LENGTH: usize = 32;

// Slices the glyph caches let go of, by length, kept for the next slices of
// the same length: a text that shows a new value every frame, as a ticker's
// does, keeps its length from one value to the next.
pub(crate) struct RcSlicePool<T> {
    by_length: Vec<Vec<Rc<[T]>>>,
}

impl<T> Default for RcSlicePool<T> {
    fn default() -> Self {
        Self {
            by_length: Vec::new(),
        }
    }
}

impl<T: Copy> RcSlicePool<T> {
    // Keeps `slice` for a later slice of its length when nothing else holds
    // it, it is short and its length has room.
    pub(crate) fn give(&mut self, mut slice: Rc<[T]>) {
        let length = slice.len();
        if length == 0 || length > LONGEST || Rc::get_mut(&mut slice).is_none() {
            return;
        }
        if self.by_length.len() <= length {
            self.by_length.resize_with(length + 1, Vec::new);
        }
        let kept = &mut self.by_length[length];
        if kept.len() < PER_LENGTH {
            if kept.capacity() == 0 {
                kept.reserve_exact(PER_LENGTH);
            }
            kept.push(slice);
        }
    }

    pub(crate) fn give_opt(&mut self, slice: Option<Rc<[T]>>) {
        if let Some(slice) = slice {
            self.give(slice);
        }
    }

    // Drops the kept slices and the room they took.
    pub(crate) fn clear(&mut self) {
        self.by_length = Vec::new();
    }

    // Takes a kept slice of `len` elements when one is pooled and uniquely owned.
    pub(crate) fn take(&mut self, len: usize) -> Option<Rc<[T]>> {
        let mut spare = self.by_length.get_mut(len)?.pop()?;
        Rc::get_mut(&mut spare).is_some().then_some(spare)
    }

    // `items` in a kept slice of their length, or in a new one.
    pub(crate) fn filled(&mut self, items: &[T]) -> Rc<[T]> {
        if let Some(mut spare) = self.take(items.len())
            && let Some(slots) = Rc::get_mut(&mut spare)
        {
            slots.copy_from_slice(items);
            return spare;
        }
        Rc::from(items)
    }
}

// Writes elements directly into a pooled slice when one is available, falling
// back to a scratch `Vec` on cold misses.
pub(crate) enum SliceSink<'a, T> {
    Slice(&'a mut [T], usize),
    Vec(&'a mut Vec<T>),
}

impl<'a, T> SliceSink<'a, T> {
    pub(crate) fn from_pooled(pooled: &'a mut Option<Rc<[T]>>, fallback: &'a mut Vec<T>) -> Self {
        match pooled.as_mut().and_then(Rc::get_mut) {
            Some(slots) => Self::Slice(slots, 0),
            None => Self::Vec(fallback),
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn reserve(&mut self, needed: usize) {
        if let Self::Vec(vec) = self {
            vec.reserve(needed.saturating_sub(vec.len()));
        }
    }

    pub(crate) fn clear(&mut self) {
        match self {
            Self::Slice(_, len) => *len = 0,
            Self::Vec(vec) => vec.clear(),
        }
    }

    pub(crate) fn push(&mut self, value: T) {
        match self {
            Self::Slice(slots, len) => {
                slots[*len] = value;
                *len += 1;
            }
            Self::Vec(vec) => vec.push(value),
        }
    }
}
