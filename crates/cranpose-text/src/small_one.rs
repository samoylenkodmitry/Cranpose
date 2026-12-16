use std::{
    fmt,
    ops::{Deref, DerefMut},
};

pub(crate) trait SpillVec<T> {
    fn from_vec(items: Vec<T>) -> Self;
    fn as_vec(&self) -> &Vec<T>;
    fn as_vec_mut(&mut self) -> &mut Vec<T>;
}

impl<T> SpillVec<T> for Vec<T> {
    #[inline]
    fn from_vec(items: Self) -> Self {
        items
    }

    #[inline]
    fn as_vec(&self) -> &Self {
        self
    }

    #[inline]
    fn as_vec_mut(&mut self) -> &mut Self {
        self
    }
}

impl<T> SpillVec<T> for Box<Vec<T>> {
    #[inline]
    fn from_vec(items: Vec<T>) -> Self {
        Self::new(items)
    }

    #[inline]
    fn as_vec(&self) -> &Vec<T> {
        self
    }

    #[inline]
    fn as_vec_mut(&mut self) -> &mut Vec<T> {
        self
    }
}

// Inline storage for zero or one item, spilling to `M` (`Vec<T>` or
// `Box<Vec<T>>`) for two or more. One word smaller than `SmallVec<[T; 1]>`
// while keeping spilled capacity across `clear` and `push` reuse cycles.
#[derive(Default)]
pub(crate) enum SmallOne<T, M = Vec<T>> {
    #[default]
    Empty,
    One(T),
    Many(M),
}

pub(crate) type SmallOneWord<T> = SmallOne<T, Box<Vec<T>>>;

impl<T, M: SpillVec<T>> SmallOne<T, M> {
    #[inline]
    pub(crate) fn new() -> Self {
        Self::Empty
    }

    #[inline]
    pub(crate) fn as_slice(&self) -> &[T] {
        match self {
            Self::Empty => &[],
            Self::One(item) => std::slice::from_ref(item),
            Self::Many(items) => items.as_vec().as_slice(),
        }
    }

    #[inline]
    pub(crate) fn as_mut_slice(&mut self) -> &mut [T] {
        match self {
            Self::Empty => &mut [],
            Self::One(item) => std::slice::from_mut(item),
            Self::Many(items) => items.as_vec_mut().as_mut_slice(),
        }
    }

    #[inline]
    pub(crate) fn clear(&mut self) {
        match self {
            Self::Empty => {}
            Self::One(_) => *self = Self::Empty,
            Self::Many(items) => items.as_vec_mut().clear(),
        }
    }

    #[inline]
    pub(crate) fn push(&mut self, value: T) {
        match self {
            Self::Empty => *self = Self::One(value),
            Self::One(_) => self.spill_with(value),
            Self::Many(items) => items.as_vec_mut().push(value),
        }
    }

    #[cold]
    #[inline(never)]
    fn spill_with(&mut self, second: T) {
        let Self::One(first) = std::mem::replace(self, Self::Empty) else {
            return;
        };
        let mut items = Vec::with_capacity(4);
        items.push(first);
        items.push(second);
        *self = Self::Many(M::from_vec(items));
    }

    #[inline]
    pub(crate) fn reserve_exact(&mut self, additional: usize) {
        match self {
            Self::Empty if additional <= 1 => {}
            Self::One(_) if additional == 0 => {}
            Self::Empty => *self = Self::Many(M::from_vec(Vec::with_capacity(additional))),
            Self::One(_) => self.spill_reserved(additional),
            Self::Many(items) => items.as_vec_mut().reserve_exact(additional),
        }
    }

    #[cold]
    #[inline(never)]
    fn spill_reserved(&mut self, additional: usize) {
        let Self::One(first) = std::mem::replace(self, Self::Empty) else {
            return;
        };
        let mut items = Vec::with_capacity(1usize.saturating_add(additional));
        items.push(first);
        *self = Self::Many(M::from_vec(items));
    }

    #[inline]
    pub(crate) fn spilled(&self) -> bool {
        matches!(self, Self::Many(_))
    }

    pub(crate) fn give_back_room(&mut self) {
        if let Self::Many(items) = self
            && items.as_vec().capacity() > 4 * items.as_vec().len()
        {
            self.fit();
        }
    }

    // Out of line, as a refill rarely gives room back.
    #[cold]
    #[inline(never)]
    fn fit(&mut self) {
        let Self::Many(items) = self else {
            return;
        };
        let vec = items.as_vec_mut();
        match vec.len() {
            0 => *self = Self::Empty,
            1 => {
                if let Some(only) = vec.pop() {
                    *self = Self::One(only);
                }
            }
            _ => vec.shrink_to_fit(),
        }
    }
}

impl<T: Clone, M: SpillVec<T>> Clone for SmallOne<T, M> {
    fn clone(&self) -> Self {
        match self.as_slice() {
            [] => Self::Empty,
            [only] => Self::One(only.clone()),
            slice => Self::Many(M::from_vec(slice.to_vec())),
        }
    }
}

impl<T: fmt::Debug, M: SpillVec<T>> fmt::Debug for SmallOne<T, M> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.as_slice()).finish()
    }
}

impl<T: PartialEq, M: SpillVec<T>> PartialEq for SmallOne<T, M> {
    fn eq(&self, other: &Self) -> bool {
        self.as_slice() == other.as_slice()
    }
}

impl<T: Eq, M: SpillVec<T>> Eq for SmallOne<T, M> {}

impl<T, M: SpillVec<T>> Deref for SmallOne<T, M> {
    type Target = [T];

    #[inline]
    fn deref(&self) -> &Self::Target {
        self.as_slice()
    }
}

impl<T, M: SpillVec<T>> DerefMut for SmallOne<T, M> {
    #[inline]
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.as_mut_slice()
    }
}

impl<'a, T, M: SpillVec<T>> IntoIterator for &'a SmallOne<T, M> {
    type Item = &'a T;
    type IntoIter = std::slice::Iter<'a, T>;

    #[inline]
    fn into_iter(self) -> Self::IntoIter {
        self.as_slice().iter()
    }
}

impl<'a, T, M: SpillVec<T>> IntoIterator for &'a mut SmallOne<T, M> {
    type Item = &'a mut T;
    type IntoIter = std::slice::IterMut<'a, T>;

    #[inline]
    fn into_iter(self) -> Self::IntoIter {
        self.as_mut_slice().iter_mut()
    }
}
