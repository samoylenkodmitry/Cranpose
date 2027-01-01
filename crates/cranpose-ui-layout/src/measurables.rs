//! The children a measure policy measures, as Compose's `List<Measurable>`.

use std::{fmt, iter::FusedIterator};

use cranpose_ui_graphics::Size;

use crate::{
    Constraints, ConstraintsHold, FlexParentData, HeldIntrinsic, IntrinsicKind, Measurable,
    ParentData, Placeable,
};

/// A list of children that [`Measurables`] reads: its length and each
/// child's measure, intrinsic sizes and parent data by the child's index. A
/// `Vec`, an array or a slice of any [`Measurable`] type is such a list, and
/// so is a list of `&dyn Measurable` for children of several types.
///
/// [`Measurables`] calls each method with an index below
/// [`len`](Self::len) only.
pub trait MeasurableList {
    /// How many children the list holds.
    fn len(&self) -> usize;

    /// Whether the list holds no child.
    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Measures the child at `index`: see [`Measurable::measure`].
    fn measure(&self, index: usize, constraints: Constraints) -> Placeable;

    /// The child's last measure: see [`Measurable::measured_hold`].
    fn measured_hold(&self, _index: usize) -> Option<(Size, ConstraintsHold)> {
        None
    }

    /// See [`Measurable::min_intrinsic_width`].
    fn min_intrinsic_width(&self, index: usize, height: f32) -> f32;

    /// See [`Measurable::max_intrinsic_width`].
    fn max_intrinsic_width(&self, index: usize, height: f32) -> f32;

    /// See [`Measurable::min_intrinsic_height`].
    fn min_intrinsic_height(&self, index: usize, width: f32) -> f32;

    /// See [`Measurable::max_intrinsic_height`].
    fn max_intrinsic_height(&self, index: usize, width: f32) -> f32;

    /// See [`Measurable::intrinsic_range`].
    fn intrinsic_range(&self, index: usize, kind: IntrinsicKind) -> HeldIntrinsic {
        let size = match kind {
            IntrinsicKind::MinWidth(height) => self.min_intrinsic_width(index, height),
            IntrinsicKind::MaxWidth(height) => self.max_intrinsic_width(index, height),
            IntrinsicKind::MinHeight(width) => self.min_intrinsic_height(index, width),
            IntrinsicKind::MaxHeight(width) => self.max_intrinsic_height(index, width),
        };
        HeldIntrinsic::exact(size, kind.cross())
    }

    /// See [`Measurable::parent_data`].
    fn parent_data(&self, _index: usize) -> ParentData {
        ParentData::default()
    }

    /// See [`Measurable::flex_parent_data`].
    fn flex_parent_data(&self, index: usize) -> FlexParentData {
        FlexParentData::from(&self.parent_data(index))
    }
}

// A slice's list: each child measures as its element. The `Vec`, array and
// slice lists forward to it.
impl<M: Measurable> MeasurableList for [M] {
    fn len(&self) -> usize {
        <[M]>::len(self)
    }

    fn measure(&self, index: usize, constraints: Constraints) -> Placeable {
        self[index].measure(constraints)
    }

    fn measured_hold(&self, index: usize) -> Option<(Size, ConstraintsHold)> {
        self[index].measured_hold()
    }

    fn min_intrinsic_width(&self, index: usize, height: f32) -> f32 {
        self[index].min_intrinsic_width(height)
    }

    fn max_intrinsic_width(&self, index: usize, height: f32) -> f32 {
        self[index].max_intrinsic_width(height)
    }

    fn min_intrinsic_height(&self, index: usize, width: f32) -> f32 {
        self[index].min_intrinsic_height(width)
    }

    fn max_intrinsic_height(&self, index: usize, width: f32) -> f32 {
        self[index].max_intrinsic_height(width)
    }

    fn intrinsic_range(&self, index: usize, kind: IntrinsicKind) -> HeldIntrinsic {
        self[index].intrinsic_range(kind)
    }

    fn flex_parent_data(&self, index: usize) -> FlexParentData {
        self[index].flex_parent_data()
    }

    fn parent_data(&self, index: usize) -> ParentData {
        self[index].parent_data()
    }
}

// The lists that hold their children as a slice does.
macro_rules! slice_list {
    ($($list:ty => [$($generics:tt)*]),* $(,)?) => {$(
        impl<$($generics)*> MeasurableList for $list {
            fn len(&self) -> usize {
                <[M]>::len(self.as_ref())
            }

            fn measure(&self, index: usize, constraints: Constraints) -> Placeable {
                <[M] as MeasurableList>::measure(self.as_ref(), index, constraints)
            }

            fn measured_hold(&self, index: usize) -> Option<(Size, ConstraintsHold)> {
                <[M] as MeasurableList>::measured_hold(self.as_ref(), index)
            }

            fn min_intrinsic_width(&self, index: usize, height: f32) -> f32 {
                <[M] as MeasurableList>::min_intrinsic_width(self.as_ref(), index, height)
            }

            fn max_intrinsic_width(&self, index: usize, height: f32) -> f32 {
                <[M] as MeasurableList>::max_intrinsic_width(self.as_ref(), index, height)
            }

            fn min_intrinsic_height(&self, index: usize, width: f32) -> f32 {
                <[M] as MeasurableList>::min_intrinsic_height(self.as_ref(), index, width)
            }

            fn max_intrinsic_height(&self, index: usize, width: f32) -> f32 {
                <[M] as MeasurableList>::max_intrinsic_height(self.as_ref(), index, width)
            }

            fn intrinsic_range(&self, index: usize, kind: IntrinsicKind) -> HeldIntrinsic {
                <[M] as MeasurableList>::intrinsic_range(self.as_ref(), index, kind)
            }

            fn flex_parent_data(&self, index: usize) -> FlexParentData {
                <[M] as MeasurableList>::flex_parent_data(self.as_ref(), index)
            }

            fn parent_data(&self, index: usize) -> ParentData {
                <[M] as MeasurableList>::parent_data(self.as_ref(), index)
            }
        }
    )*};
}

slice_list!(
    Vec<M> => [M: Measurable],
    [M; N] => [M: Measurable, const N: usize],
    &[M] => [M: Measurable],
);

// The list of a layout with no children, whose methods `Measurables` never
// calls.
struct NoChildren;

impl MeasurableList for NoChildren {
    fn len(&self) -> usize {
        0
    }

    fn measure(&self, index: usize, _: Constraints) -> Placeable {
        no_child(index)
    }

    fn min_intrinsic_width(&self, index: usize, _: f32) -> f32 {
        no_child(index)
    }

    fn max_intrinsic_width(&self, index: usize, _: f32) -> f32 {
        no_child(index)
    }

    fn min_intrinsic_height(&self, index: usize, _: f32) -> f32 {
        no_child(index)
    }

    fn max_intrinsic_height(&self, index: usize, _: f32) -> f32 {
        no_child(index)
    }
}

#[cold]
fn no_child(index: usize) -> ! {
    panic!("index {index} is past the end of 0 measurables")
}

/// One child of a [`Measurables`]: a view of the child at its index in the
/// list its layout owns, which it copies freely. It measures as the child
/// does.
#[derive(Clone, Copy)]
pub struct MeasurableRef<'a> {
    list: &'a dyn MeasurableList,
    index: usize,
}

impl MeasurableRef<'_> {
    /// The child's index among its parent's children.
    pub fn index(self) -> usize {
        self.index
    }

    /// Measures the child: see [`Measurable::measure`].
    pub fn measure(self, constraints: Constraints) -> Placeable {
        self.list.measure(self.index, constraints)
    }

    /// See [`Measurable::measured_hold`].
    pub fn measured_hold(self) -> Option<(Size, ConstraintsHold)> {
        self.list.measured_hold(self.index)
    }

    /// See [`Measurable::min_intrinsic_width`].
    pub fn min_intrinsic_width(self, height: f32) -> f32 {
        self.list.min_intrinsic_width(self.index, height)
    }

    /// See [`Measurable::max_intrinsic_width`].
    pub fn max_intrinsic_width(self, height: f32) -> f32 {
        self.list.max_intrinsic_width(self.index, height)
    }

    /// See [`Measurable::min_intrinsic_height`].
    pub fn min_intrinsic_height(self, width: f32) -> f32 {
        self.list.min_intrinsic_height(self.index, width)
    }

    /// See [`Measurable::max_intrinsic_height`].
    pub fn max_intrinsic_height(self, width: f32) -> f32 {
        self.list.max_intrinsic_height(self.index, width)
    }

    /// See [`Measurable::intrinsic_range`].
    pub fn intrinsic_range(self, kind: IntrinsicKind) -> HeldIntrinsic {
        self.list.intrinsic_range(self.index, kind)
    }

    /// See [`Measurable::flex_parent_data`].
    pub fn flex_parent_data(self) -> FlexParentData {
        self.list.flex_parent_data(self.index)
    }

    /// See [`Measurable::parent_data`].
    pub fn parent_data(self) -> ParentData {
        self.list.parent_data(self.index)
    }
}

impl Measurable for MeasurableRef<'_> {
    fn measure(&self, constraints: Constraints) -> Placeable {
        (*self).measure(constraints)
    }

    fn measured_hold(&self) -> Option<(Size, ConstraintsHold)> {
        (*self).measured_hold()
    }

    fn min_intrinsic_width(&self, height: f32) -> f32 {
        (*self).min_intrinsic_width(height)
    }

    fn max_intrinsic_width(&self, height: f32) -> f32 {
        (*self).max_intrinsic_width(height)
    }

    fn min_intrinsic_height(&self, width: f32) -> f32 {
        (*self).min_intrinsic_height(width)
    }

    fn max_intrinsic_height(&self, width: f32) -> f32 {
        (*self).max_intrinsic_height(width)
    }

    fn intrinsic_range(&self, kind: IntrinsicKind) -> HeldIntrinsic {
        (*self).intrinsic_range(kind)
    }

    fn flex_parent_data(&self) -> FlexParentData {
        (*self).flex_parent_data()
    }

    fn parent_data(&self) -> ParentData {
        (*self).parent_data()
    }
}

impl fmt::Debug for MeasurableRef<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MeasurableRef")
            .field("index", &self.index)
            .finish()
    }
}

/// The children a [`MeasurePolicy`](crate::MeasurePolicy) measures and
/// places, in their order: Compose's `List<Measurable>`. It is a view of a
/// list its layout owns, so it copies freely. Iterate it, or take a child by
/// its index with [`get`](Self::get) or [`at`](Self::at), for each child as a
/// [`MeasurableRef`], which measures as the child does.
///
/// ```
/// use cranpose_ui_layout::{Measurable, Measurables};
///
/// fn widest(children: Measurables<'_>, height: f32) -> f32 {
///     children
///         .iter()
///         .map(|child| child.max_intrinsic_width(height))
///         .fold(0.0, f32::max)
/// }
///
/// let none: Vec<&dyn Measurable> = Vec::new();
/// assert_eq!(widest(Measurables::new(&none), 10.0), 0.0);
/// ```
#[derive(Clone, Copy)]
pub struct Measurables<'a> {
    list: &'a dyn MeasurableList,
    // The list's length, read once: a policy reads it often.
    len: usize,
}

impl<'a> Measurables<'a> {
    /// A view of the children `list` holds.
    pub fn new(list: &'a dyn MeasurableList) -> Self {
        Self {
            list,
            len: list.len(),
        }
    }

    /// No children, as a layout without content has.
    pub fn empty() -> Self {
        Self {
            list: &NoChildren,
            len: 0,
        }
    }

    /// How many children there are.
    pub fn len(self) -> usize {
        self.len
    }

    /// Whether there is no child.
    pub fn is_empty(self) -> bool {
        self.len == 0
    }

    /// The child at `index`; `None` past the end.
    pub fn get(self, index: usize) -> Option<MeasurableRef<'a>> {
        (index < self.len).then_some(MeasurableRef {
            list: self.list,
            index,
        })
    }

    /// The child at `index`. Panics past the end, as indexing a slice does.
    pub fn at(self, index: usize) -> MeasurableRef<'a> {
        let len = self.len;
        self.get(index)
            .unwrap_or_else(|| panic!("index {index} is past the end of {len} measurables"))
    }

    /// The first child; `None` without children.
    pub fn first(self) -> Option<MeasurableRef<'a>> {
        self.get(0)
    }

    /// The last child; `None` without children.
    pub fn last(self) -> Option<MeasurableRef<'a>> {
        self.get(self.len.checked_sub(1)?)
    }

    /// The first `count` children, or all of them when there are fewer, as
    /// Kotlin's `List.take`.
    pub fn take(self, count: usize) -> Self {
        Self {
            list: self.list,
            len: self.len.min(count),
        }
    }

    /// The children in their order.
    pub fn iter(self) -> MeasurablesIter<'a> {
        MeasurablesIter {
            list: self.list,
            front: 0,
            back: self.len,
        }
    }
}

impl<'a> IntoIterator for Measurables<'a> {
    type Item = MeasurableRef<'a>;
    type IntoIter = MeasurablesIter<'a>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl fmt::Debug for Measurables<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Measurables")
            .field("len", &self.len())
            .finish()
    }
}

/// The children of a [`Measurables`], in their order.
#[derive(Clone)]
pub struct MeasurablesIter<'a> {
    list: &'a dyn MeasurableList,
    front: usize,
    back: usize,
}

impl<'a> Iterator for MeasurablesIter<'a> {
    type Item = MeasurableRef<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.front == self.back {
            return None;
        }
        let child = MeasurableRef {
            list: self.list,
            index: self.front,
        };
        self.front += 1;
        Some(child)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let len = self.back - self.front;
        (len, Some(len))
    }
}

impl DoubleEndedIterator for MeasurablesIter<'_> {
    fn next_back(&mut self) -> Option<Self::Item> {
        if self.front == self.back {
            return None;
        }
        self.back -= 1;
        Some(MeasurableRef {
            list: self.list,
            index: self.back,
        })
    }
}

impl ExactSizeIterator for MeasurablesIter<'_> {}

impl FusedIterator for MeasurablesIter<'_> {}

impl fmt::Debug for MeasurablesIter<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MeasurablesIter")
            .field("front", &self.front)
            .field("back", &self.back)
            .finish()
    }
}
