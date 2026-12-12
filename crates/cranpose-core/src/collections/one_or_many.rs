//! Inline storage for zero or one item, spilling to a [`Vec`] for two or more.

use std::{
    fmt,
    ops::{Deref, DerefMut},
};

#[derive(Clone)]
enum Storage<T> {
    Empty,
    One(T),
    Many(Vec<T>),
}

/// A sequence that keeps zero or one `T` inline and spills to a [`Vec`] once a
/// second item is pushed.
///
/// Types with a niche (references or enums) pay no discriminant overhead over `T` itself.
#[derive(Clone)]
pub struct OneOrMany<T>(Storage<T>);

impl<T> Default for OneOrMany<T> {
    #[inline]
    fn default() -> Self {
        Self::new()
    }
}

impl<T: fmt::Debug> fmt::Debug for OneOrMany<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.as_slice()).finish()
    }
}

impl<T: PartialEq> PartialEq for OneOrMany<T> {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        self.as_slice() == other.as_slice()
    }
}

impl<T: Eq> Eq for OneOrMany<T> {}

impl<T> OneOrMany<T> {
    /// Creates an empty sequence with no heap allocation.
    #[inline]
    pub const fn new() -> Self {
        Self(Storage::Empty)
    }

    /// Returns the items as a slice.
    #[inline]
    pub fn as_slice(&self) -> &[T] {
        match &self.0 {
            Storage::Empty => &[],
            Storage::One(item) => std::slice::from_ref(item),
            Storage::Many(items) => items.as_slice(),
        }
    }

    /// Returns the items as a mutable slice.
    #[inline]
    pub fn as_mut_slice(&mut self) -> &mut [T] {
        match &mut self.0 {
            Storage::Empty => &mut [],
            Storage::One(item) => std::slice::from_mut(item),
            Storage::Many(items) => items.as_mut_slice(),
        }
    }

    /// Ensures room for `additional` more items without reallocating.
    ///
    /// Reserving room for a single item on an empty sequence stays inline and
    /// does not allocate.
    pub fn reserve_exact(&mut self, additional: usize) {
        if additional == 0 {
            return;
        }
        match &mut self.0 {
            Storage::Empty => {
                if additional > 1 {
                    self.0 = Storage::Many(Vec::with_capacity(additional));
                }
            }
            Storage::One(_) => self.spill_with_additional(additional),
            Storage::Many(items) => items.reserve_exact(additional),
        }
    }

    /// Appends `value` to the end of the sequence.
    #[inline]
    pub fn push(&mut self, value: T) {
        match &mut self.0 {
            Storage::Empty => self.0 = Storage::One(value),
            Storage::Many(items) => items.push(value),
            Storage::One(_) => self.spill_and_push(value),
        }
    }

    /// Inserts `value` at `index`, shifting elements from `index` onward right.
    ///
    /// # Panics
    ///
    /// Panics if `index > self.len()`.
    #[cold]
    #[inline(never)]
    pub fn insert(&mut self, index: usize, value: T) {
        assert!(
            index <= self.len(),
            "insert index {index} exceeds length {}",
            self.len()
        );
        match &mut self.0 {
            Storage::Empty => self.0 = Storage::One(value),
            Storage::One(_) => {
                if let Storage::One(first) = std::mem::replace(&mut self.0, Storage::Empty) {
                    let items = if index == 0 {
                        vec![value, first]
                    } else {
                        vec![first, value]
                    };
                    self.0 = Storage::Many(items);
                }
            }
            Storage::Many(items) => items.insert(index, value),
        }
    }

    /// Removes all items and keeps any existing heap allocation.
    #[inline]
    pub fn clear(&mut self) {
        match &mut self.0 {
            Storage::Empty => {}
            Storage::One(_) => self.0 = Storage::Empty,
            Storage::Many(items) => items.clear(),
        }
    }

    /// Releases unused capacity and collapses zero or one item back inline.
    #[cold]
    #[inline(never)]
    pub fn shrink_to_fit(&mut self) {
        if let Storage::Many(items) = &mut self.0 {
            if items.is_empty() {
                self.0 = Storage::Empty;
            } else if items.len() == 1 {
                if let Some(only) = items.pop() {
                    self.0 = Storage::One(only);
                }
            } else {
                items.shrink_to_fit();
            }
        }
    }

    /// Number of items that fit without growing: `0` when empty; `1` when inline;
    /// or the backing `Vec` capacity when spilled.
    #[inline]
    pub fn capacity(&self) -> usize {
        match &self.0 {
            Storage::Empty => 0,
            Storage::One(_) => 1,
            Storage::Many(items) => items.capacity(),
        }
    }

    /// Backing heap allocation capacity in items (`0` when stored inline).
    #[inline]
    pub fn heap_capacity(&self) -> usize {
        match &self.0 {
            Storage::Empty | Storage::One(_) => 0,
            Storage::Many(items) => items.capacity(),
        }
    }

    /// Drops every item from `len` onward, passing each removed item to
    /// `on_drop` in order.
    pub fn truncate_with(&mut self, len: usize, mut on_drop: impl FnMut(T)) {
        match &mut self.0 {
            Storage::Empty => {}
            Storage::One(_) => {
                if len == 0
                    && let Storage::One(item) = std::mem::replace(&mut self.0, Storage::Empty)
                {
                    on_drop(item);
                }
            }
            Storage::Many(items) => {
                if len < items.len() {
                    for item in items.drain(len..) {
                        on_drop(item);
                    }
                }
            }
        }
    }

    /// Splits off the tail starting at `at` into a [`Vec`].
    ///
    /// # Panics
    ///
    /// Panics if `at > self.len()`.
    #[cold]
    #[inline(never)]
    pub fn split_off_vec(&mut self, at: usize) -> Vec<T> {
        assert!(
            at <= self.len(),
            "split index {at} exceeds length {}",
            self.len()
        );
        match &mut self.0 {
            Storage::Empty => Vec::new(),
            Storage::One(_) => {
                if at == 0
                    && let Storage::One(item) = std::mem::replace(&mut self.0, Storage::Empty)
                {
                    vec![item]
                } else {
                    Vec::new()
                }
            }
            Storage::Many(items) => items.split_off(at),
        }
    }

    #[cold]
    #[inline(never)]
    fn spill_and_push(&mut self, value: T) {
        if let Storage::One(first) = std::mem::replace(&mut self.0, Storage::Empty) {
            self.0 = Storage::Many(vec![first, value]);
        }
    }

    #[cold]
    #[inline(never)]
    fn spill_with_additional(&mut self, additional: usize) {
        if let Storage::One(first) = std::mem::replace(&mut self.0, Storage::Empty) {
            let cap = additional.checked_add(1).expect("capacity overflow");
            let mut items = Vec::with_capacity(cap);
            items.push(first);
            self.0 = Storage::Many(items);
        }
    }
}

impl<T> Deref for OneOrMany<T> {
    type Target = [T];

    #[inline]
    fn deref(&self) -> &Self::Target {
        self.as_slice()
    }
}

impl<T> DerefMut for OneOrMany<T> {
    #[inline]
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.as_mut_slice()
    }
}

enum IntoIterInner<T> {
    One(Option<T>),
    Many(std::vec::IntoIter<T>),
}

/// Owning iterator over a [`OneOrMany`].
pub struct IntoIter<T>(IntoIterInner<T>);

impl<T> Iterator for IntoIter<T> {
    type Item = T;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        match &mut self.0 {
            IntoIterInner::One(item) => item.take(),
            IntoIterInner::Many(iter) => iter.next(),
        }
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        let len = self.len();
        (len, Some(len))
    }
}

impl<T> ExactSizeIterator for IntoIter<T> {
    #[inline]
    fn len(&self) -> usize {
        match &self.0 {
            IntoIterInner::One(item) => usize::from(item.is_some()),
            IntoIterInner::Many(iter) => iter.len(),
        }
    }
}

impl<T> Extend<T> for OneOrMany<T> {
    #[cold]
    #[inline(never)]
    fn extend<I: IntoIterator<Item = T>>(&mut self, iter: I) {
        let mut iter = iter.into_iter();
        let Some(first) = iter.next() else {
            return;
        };
        self.push(first);
        let Some(second) = iter.next() else {
            return;
        };
        self.reserve_exact(1 + iter.size_hint().0);
        self.push(second);
        if let Storage::Many(items) = &mut self.0 {
            items.extend(iter);
        }
    }
}

impl<T> IntoIterator for OneOrMany<T> {
    type Item = T;
    type IntoIter = IntoIter<T>;

    #[inline]
    fn into_iter(self) -> Self::IntoIter {
        IntoIter(match self.0 {
            Storage::Empty => IntoIterInner::One(None),
            Storage::One(item) => IntoIterInner::One(Some(item)),
            Storage::Many(items) => IntoIterInner::Many(items.into_iter()),
        })
    }
}

impl<'a, T> IntoIterator for &'a OneOrMany<T> {
    type Item = &'a T;
    type IntoIter = std::slice::Iter<'a, T>;

    #[inline]
    fn into_iter(self) -> Self::IntoIter {
        self.as_slice().iter()
    }
}

impl<'a, T> IntoIterator for &'a mut OneOrMany<T> {
    type Item = &'a mut T;
    type IntoIter = std::slice::IterMut<'a, T>;

    #[inline]
    fn into_iter(self) -> Self::IntoIter {
        self.as_mut_slice().iter_mut()
    }
}

#[cfg(test)]
#[path = "tests/one_or_many_tests.rs"]
mod tests;
