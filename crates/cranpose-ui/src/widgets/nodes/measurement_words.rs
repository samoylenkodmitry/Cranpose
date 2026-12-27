//! A measurement in the words that a node's cache keeps in place.

use std::cell::Cell;

use cranpose_ui_layout::{AlignmentLines, AxisHold, BoundRange, Constraints, ConstraintsHold};

use crate::{
    layout::{MeasuredNode, OwnSize},
    modifier::{Point, Size},
};

// Whether two lengths are the same number. The lengths of a query lie in
// float registers, from which a comparison of their bits would move them.
#[inline]
fn is_same(one: f32, other: f32) -> bool {
    BoundRange::exactly(one).contains(other)
}

// The constraints of one axis.
#[derive(Clone, Copy)]
struct AxisBounds {
    min: f32,
    max: f32,
}

#[inline]
fn axes(constraints: Constraints) -> (AxisBounds, AxisBounds) {
    let width = AxisBounds {
        min: constraints.min_width,
        max: constraints.max_width,
    };
    let height = AxisBounds {
        min: constraints.min_height,
        max: constraints.max_height,
    };
    (width, height)
}

// The constraints under which a measurement was made, each axis open from
// zero to its length or fixed at it.
#[derive(Clone, Copy, Default, PartialEq)]
pub(super) struct Key {
    width: f32,
    height: f32,
    fixed: Fixed,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Fixed(u8);

const FIXED_WIDTH: u8 = 1 << 0;
const FIXED_HEIGHT: u8 = 1 << 1;

impl Key {
    // `None` for an axis with another minimum than zero and its maximum.
    #[inline]
    pub(super) fn of(constraints: Constraints) -> Option<Self> {
        let is_open = |min: f32| min.to_bits() == 0;
        let is_fixed = |min: f32, max: f32| min.to_bits() == max.to_bits();
        let mut fixed = 0;
        if !is_open(constraints.min_width) {
            if !is_fixed(constraints.min_width, constraints.max_width) {
                return None;
            }
            fixed |= FIXED_WIDTH;
        }
        if !is_open(constraints.min_height) {
            if !is_fixed(constraints.min_height, constraints.max_height) {
                return None;
            }
            fixed |= FIXED_HEIGHT;
        }
        Some(Self {
            width: constraints.max_width,
            height: constraints.max_height,
            fixed: Fixed(fixed),
        })
    }

    #[inline]
    fn axis(self, length: f32, fixed: u8) -> AxisBounds {
        AxisBounds {
            min: if self.fixed.0 & fixed != 0 {
                length
            } else {
                0.0
            },
            max: length,
        }
    }

    #[inline]
    fn width(self) -> AxisBounds {
        self.axis(self.width, FIXED_WIDTH)
    }

    #[inline]
    fn height(self) -> AxisBounds {
        self.axis(self.height, FIXED_HEIGHT)
    }

    // Whether this is the key of `constraints`. A query under others differs
    // by its maximum first.
    #[inline]
    pub(super) fn is_of(self, constraints: Constraints) -> bool {
        is_same(self.width, constraints.max_width)
            && is_same(self.height, constraints.max_height)
            && is_same(self.width().min, constraints.min_width)
            && is_same(self.height().min, constraints.min_height)
    }

    #[inline]
    pub(super) fn constraints(self) -> Constraints {
        let (width, height) = (self.width(), self.height());
        Constraints {
            min_width: width.min,
            max_width: width.max,
            min_height: height.min,
            max_height: height.max,
        }
    }
}

// The minimums for which a measurement holds: up to an end, or that end
// alone. The end is the measured size, the minimum of the key or a value.
#[derive(Clone, Copy)]
#[repr(u8)]
enum MinForm {
    UpToSize,
    AtKey,
    UpToValue,
    AtSize,
    AtValue,
}

// The maximums for which a measurement holds: from the measured size or a
// value on, up to a value if one ends them, or the maximum of the key or a
// value alone.
#[derive(Clone, Copy)]
#[repr(u8)]
enum MaxForm {
    FromSize,
    FromValue,
    SizeToValue,
    Between,
    AtKey,
    AtValue,
}

// Both forms of one axis in a byte.
#[derive(Clone, Copy, PartialEq, Eq)]
struct AxisForm(u8);

const MAX_FORM_SHIFT: u32 = 3;

impl AxisForm {
    // Any constraints that keep the measured size within them.
    const SIZED: Self = Self::of(MinForm::UpToSize, MaxForm::FromSize);
    // The same maximums under the minimum of the key alone.
    const SIZED_AT_KEY: Self = Self::of(MinForm::AtKey, MaxForm::FromSize);

    const fn of(min: MinForm, max: MaxForm) -> Self {
        Self(min as u8 | (max as u8) << MAX_FORM_SHIFT)
    }

    #[inline]
    fn min(self) -> MinForm {
        match self.0 & ((1 << MAX_FORM_SHIFT) - 1) {
            0 => MinForm::UpToSize,
            1 => MinForm::AtKey,
            2 => MinForm::UpToValue,
            3 => MinForm::AtSize,
            _ => MinForm::AtValue,
        }
    }

    #[inline]
    fn max(self) -> MaxForm {
        match self.0 >> MAX_FORM_SHIFT {
            0 => MaxForm::FromSize,
            1 => MaxForm::FromValue,
            2 => MaxForm::SizeToValue,
            3 => MaxForm::Between,
            4 => MaxForm::AtKey,
            _ => MaxForm::AtValue,
        }
    }

    // Whether both forms are `SIZED` or `SIZED_AT_KEY`, as nearly all are.
    #[inline]
    fn are_sized(width: Self, height: Self) -> bool {
        (width.0 | height.0) & !Self::SIZED_AT_KEY.0 == 0
    }

    // The form of `hold` when it is one of the two sized ones.
    #[inline]
    fn sized(hold: AxisHold, key: AxisBounds, size: f32) -> Option<Self> {
        if hold.max != BoundRange::from(size) {
            None
        } else if hold.min == BoundRange::up_to(size) {
            Some(Self::SIZED)
        } else if hold.min == BoundRange::exactly(key.min) {
            Some(Self::SIZED_AT_KEY)
        } else {
            None
        }
    }

    // The hold of a sized form.
    #[inline]
    fn sized_hold(self, key: AxisBounds, size: f32) -> AxisHold {
        AxisHold {
            min: if self == Self::SIZED {
                BoundRange::up_to(size)
            } else {
                BoundRange::exactly(key.min)
            },
            max: BoundRange::from(size),
        }
    }

    // Whether the hold of a sized form contains the constraints of an axis.
    #[inline]
    fn sized_contains(self, query: AxisBounds, key: AxisBounds, size: f32) -> bool {
        query.max >= size
            && if self == Self::SIZED {
                query.min <= size
            } else {
                is_same(query.min, key.min)
            }
    }
}

const VALUES: usize = 2;

// The values that the forms of a hold name, in the order in which they name
// them, in front of the baselines.
#[derive(Clone, Copy)]
struct Values {
    values: [f32; VALUES],
    len: usize,
    room: usize,
}

impl Values {
    // `None` when no room is left.
    #[inline]
    fn push(&mut self, value: f32) -> Option<()> {
        *self.values[..self.room].get_mut(self.len)? = value;
        self.len += 1;
        Some(())
    }

    #[inline]
    fn next(&mut self) -> f32 {
        let value = self.values[self.len];
        self.len += 1;
        value
    }

    fn push_axis(&mut self, hold: AxisHold, key: AxisBounds, size: f32) -> Option<AxisForm> {
        let BoundRange { low, high } = hold.min;
        let min = if low == f32::NEG_INFINITY {
            if is_same(high, size) {
                MinForm::UpToSize
            } else {
                self.push(high)?;
                MinForm::UpToValue
            }
        } else if !is_same(low, high) {
            return None;
        } else if is_same(high, key.min) {
            MinForm::AtKey
        } else if is_same(high, size) {
            MinForm::AtSize
        } else {
            self.push(high)?;
            MinForm::AtValue
        };
        let BoundRange { low, high } = hold.max;
        let max = if high == f32::INFINITY && is_same(low, size) {
            MaxForm::FromSize
        } else if is_same(low, high) {
            if is_same(high, key.max) {
                MaxForm::AtKey
            } else {
                self.push(high)?;
                MaxForm::AtValue
            }
        } else if is_same(low, size) {
            self.push(high)?;
            MaxForm::SizeToValue
        } else {
            self.push(low)?;
            if high == f32::INFINITY {
                MaxForm::FromValue
            } else {
                self.push(high)?;
                MaxForm::Between
            }
        };
        Some(AxisForm::of(min, max))
    }

    fn next_axis(&mut self, form: AxisForm, key: AxisBounds, size: f32) -> AxisHold {
        let min = match form.min() {
            MinForm::UpToSize => BoundRange::up_to(size),
            MinForm::UpToValue => BoundRange::up_to(self.next()),
            MinForm::AtSize => BoundRange::exactly(size),
            MinForm::AtKey => BoundRange::exactly(key.min),
            MinForm::AtValue => BoundRange::exactly(self.next()),
        };
        let max = match form.max() {
            MaxForm::FromSize => BoundRange::from(size),
            MaxForm::FromValue => BoundRange::from(self.next()),
            MaxForm::SizeToValue => BoundRange {
                low: size,
                high: self.next(),
            },
            MaxForm::Between => BoundRange {
                low: self.next(),
                high: self.next(),
            },
            MaxForm::AtKey => BoundRange::exactly(key.max),
            MaxForm::AtValue => BoundRange::exactly(self.next()),
        };
        AxisHold { min, max }
    }

    // Whether the hold that `next_axis` reads contains `query`.
    #[inline]
    fn next_axis_contains(
        &mut self,
        form: AxisForm,
        query: AxisBounds,
        key: AxisBounds,
        size: f32,
    ) -> bool {
        // Each side takes its values, whatever the other one says.
        let min = match form.min() {
            MinForm::UpToSize => query.min <= size,
            MinForm::AtKey => is_same(query.min, key.min),
            MinForm::UpToValue => query.min <= self.next(),
            MinForm::AtSize => is_same(query.min, size),
            MinForm::AtValue => is_same(query.min, self.next()),
        };
        let max = match form.max() {
            MaxForm::FromSize => query.max >= size,
            MaxForm::FromValue => query.max >= self.next(),
            MaxForm::SizeToValue => (size..=self.next()).contains(&query.max),
            MaxForm::Between => (self.next()..=self.next()).contains(&query.max),
            MaxForm::AtKey => is_same(query.max, key.max),
            MaxForm::AtValue => is_same(query.max, self.next()),
        };
        min && max
    }
}

// What the hold of a measurement takes to be asked.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum HoldForms {
    None,
    Sized,
    WithValues,
}

// What the words of a measurement tell beside its key: whether it holds for
// other constraints, how many baselines it has and which of its parts lie in
// the cold ones, for which the words have no form.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Contents(u8);

impl Contents {
    const HOLD: Self = Self(1 << 0);
    const ONE_BASELINE: Self = Self(1 << 1);
    const TWO_BASELINES: Self = Self(1 << 2);
    pub(super) const COLD_KEY: Self = Self(1 << 3);
    pub(super) const COLD_HOLD: Self = Self(1 << 4);
    // The size that the parent sees, where it is not the node's own, the
    // offset and the baselines.
    pub(super) const COLD_SEEN: Self = Self(1 << 5);
    pub(super) const COLD_ASKED: Self = Self(Self::COLD_KEY.0 | Self::COLD_HOLD.0);
    pub(super) const COLD: Self = Self(Self::COLD_ASKED.0 | Self::COLD_SEEN.0);
    pub(super) const ANY_HOLD: Self = Self(Self::HOLD.0 | Self::COLD_HOLD.0);

    #[inline]
    pub(super) fn has(self, any: Self) -> bool {
        self.0 & any.0 != 0
    }

    #[inline]
    fn insert(&mut self, contents: Self) {
        self.0 |= contents.0;
    }
}

// The last measurement of a node, but for its size, which the node's layout
// state holds.
#[derive(Clone, Copy)]
pub(super) struct MeasurementWords {
    lengths: [f32; 2],
    // Those of the hold from the front, the baselines from the back.
    values: [f32; VALUES],
    fixed: Fixed,
    width: AxisForm,
    height: AxisForm,
    contents: Contents,
}

const _: () = assert!(
    size_of::<MeasurementWords>() == 20,
    "MeasurementWords stays 20 B"
);

impl Default for MeasurementWords {
    fn default() -> Self {
        Self::of_key(Key::default())
    }
}

impl MeasurementWords {
    #[inline]
    fn of_key(key: Key) -> Self {
        Self {
            lengths: [key.width, key.height],
            values: [0.0; VALUES],
            fixed: key.fixed,
            width: AxisForm::SIZED,
            height: AxisForm::SIZED,
            contents: Contents::default(),
        }
    }

    // The words of `measured`, made under `constraints`, that holds for the
    // constraints of `hold` too: `None` when a part of it has no form here.
    #[inline]
    pub(super) fn of(
        constraints: Constraints,
        measured: &MeasuredNode,
        hold: Option<&ConstraintsHold>,
    ) -> Option<Self> {
        let key = Key::of(constraints)?;
        let mut words = Self::of_key(key);
        if !words.see(measured) {
            return None;
        }
        if let Some(hold) = hold
            && !words.hold_for(key, hold, measured.size)
        {
            return None;
        }
        Some(words)
    }

    // The words of `measured` and the parts of it that they have no form for.
    pub(super) fn without_cold(
        constraints: Constraints,
        measured: &MeasuredNode,
        hold: Option<&ConstraintsHold>,
    ) -> Self {
        let key = Key::of(constraints);
        let mut words = Self::of_key(key.unwrap_or_default());
        if key.is_none() {
            words.contents.insert(Contents::COLD_KEY);
        }
        if !words.see(measured) {
            words.contents.insert(Contents::COLD_SEEN);
        }
        // The forms of a hold name bounds of the key.
        if let Some(hold) = hold
            && !key.is_some_and(|key| words.hold_for(key, hold, measured.size))
        {
            words.contents.insert(Contents::COLD_HOLD);
        }
        words
    }

    // Whether the words have a form for what the parent sees of `measured`.
    #[inline]
    fn see(&mut self, measured: &MeasuredNode) -> bool {
        let Point { x, y } = measured.offset;
        if x.to_bits() != 0 || y.to_bits() != 0 || measured.own_size != OwnSize::AsSeen {
            return false;
        }
        let lines = measured.alignment_lines;
        match (lines.first_baseline(), lines.last_baseline()) {
            (None, None) => {}
            (Some(first), Some(last)) => {
                self.values[VALUES - 1] = last;
                if first.to_bits() == last.to_bits() {
                    self.contents.insert(Contents::ONE_BASELINE);
                } else {
                    self.values[VALUES - 2] = first;
                    self.contents.insert(Contents::TWO_BASELINES);
                }
            }
            _ => return false,
        }
        true
    }

    // Whether the words have a form for `hold` beside the baselines.
    #[inline]
    fn hold_for(&mut self, key: Key, hold: &ConstraintsHold, size: Size) -> bool {
        let width = AxisForm::sized(hold.width, key.width(), size.width);
        let height = AxisForm::sized(hold.height, key.height(), size.height);
        let (Some(width), Some(height)) = (width, height) else {
            return self.hold_with_values(key, hold, size);
        };
        self.set_hold(width, height);
        true
    }

    #[inline]
    fn set_hold(&mut self, width: AxisForm, height: AxisForm) {
        self.width = width;
        self.height = height;
        self.contents.insert(Contents::HOLD);
    }

    #[inline(never)]
    fn hold_with_values(&mut self, key: Key, hold: &ConstraintsHold, size: Size) -> bool {
        let mut values = self.values();
        let Some(width) = values.push_axis(hold.width, key.width(), size.width) else {
            return false;
        };
        let Some(height) = values.push_axis(hold.height, key.height(), size.height) else {
            return false;
        };
        self.values = values.values;
        self.set_hold(width, height);
        true
    }

    #[inline]
    fn values(self) -> Values {
        Values {
            values: self.values,
            len: 0,
            room: VALUES - self.baselines(),
        }
    }

    #[inline]
    fn baselines(self) -> usize {
        if self.contents.has(Contents::TWO_BASELINES) {
            2
        } else {
            usize::from(self.contents.has(Contents::ONE_BASELINE))
        }
    }

    #[inline]
    pub(super) fn contents(self) -> Contents {
        self.contents
    }

    #[inline]
    fn key(self) -> Key {
        let [width, height] = self.lengths;
        Key {
            width,
            height,
            fixed: self.fixed,
        }
    }

    #[inline]
    pub(super) fn hold(self, size: Size) -> Option<ConstraintsHold> {
        if !self.contents.has(Contents::HOLD) {
            return None;
        }
        if !AxisForm::are_sized(self.width, self.height) {
            return Some(self.hold_of_values(size));
        }
        let key = self.key();
        Some(ConstraintsHold {
            width: self.width.sized_hold(key.width(), size.width),
            height: self.height.sized_hold(key.height(), size.height),
        })
    }

    #[inline(never)]
    fn hold_of_values(self, size: Size) -> ConstraintsHold {
        let mut values = self.values();
        let key = self.key();
        ConstraintsHold {
            width: values.next_axis(self.width, key.width(), size.width),
            height: values.next_axis(self.height, key.height(), size.height),
        }
    }

    // The same for a hold of any forms.
    #[inline]
    pub(super) fn hold_contains(self, query: Constraints, size: Size) -> bool {
        let (key, (width, height)) = (self.key(), axes(query));
        let mut values = self.values();
        values.next_axis_contains(self.width, width, key.width(), size.width)
            && values.next_axis_contains(self.height, height, key.height(), size.height)
    }
}

// Cell-backed view of `MeasurementWords` split by field so hot cache queries
// read only `contents` and `key` without copying `values`.
pub(super) struct MeasurementWordsCells {
    lengths: Cell<[f32; 2]>,
    values: Cell<[f32; VALUES]>,
    fixed: Cell<Fixed>,
    width: Cell<AxisForm>,
    height: Cell<AxisForm>,
    contents: Cell<Contents>,
}

const _: () = assert!(
    size_of::<MeasurementWordsCells>() == 20,
    "MeasurementWordsCells stays 20 B"
);

impl Default for MeasurementWordsCells {
    #[inline]
    fn default() -> Self {
        Self {
            lengths: Cell::new([0.0; 2]),
            values: Cell::new([0.0; VALUES]),
            fixed: Cell::new(Fixed::default()),
            width: Cell::new(AxisForm::SIZED),
            height: Cell::new(AxisForm::SIZED),
            contents: Cell::new(Contents::default()),
        }
    }
}

impl MeasurementWordsCells {
    #[inline]
    pub(super) fn get(&self) -> MeasurementWords {
        MeasurementWords {
            lengths: self.lengths.get(),
            values: self.values.get(),
            fixed: self.fixed.get(),
            width: self.width.get(),
            height: self.height.get(),
            contents: self.contents.get(),
        }
    }

    #[inline]
    pub(super) fn set(&self, words: MeasurementWords) {
        self.lengths.set(words.lengths);
        self.values.set(words.values);
        self.fixed.set(words.fixed);
        self.width.set(words.width);
        self.height.set(words.height);
        self.contents.set(words.contents);
    }

    #[inline]
    pub(super) fn clear(&self) {
        self.lengths.set([0.0; 2]);
        self.fixed.set(Fixed::default());
        self.contents.set(Contents::default());
    }

    #[inline]
    pub(super) fn contents(&self) -> Contents {
        self.contents.get()
    }

    #[inline]
    pub(super) fn key(&self) -> Key {
        let [width, height] = self.lengths.get();
        Key {
            width,
            height,
            fixed: self.fixed.get(),
        }
    }

    #[inline]
    pub(super) fn move_key(&self, key: Key) {
        self.lengths.set([key.width, key.height]);
        self.fixed.set(key.fixed);
    }

    #[inline]
    pub(super) fn clear_hold(&self) {
        let mut contents = self.contents.get();
        contents.0 &= !Contents::ANY_HOLD.0;
        self.contents.set(contents);
    }

    #[inline]
    pub(super) fn alignment_lines(&self) -> AlignmentLines {
        let contents = self.contents.get();
        if !contents.has(Contents::ONE_BASELINE) && !contents.has(Contents::TWO_BASELINES) {
            return AlignmentLines::default();
        }
        let values = self.values.get();
        let last = Some(values[VALUES - 1]);
        if contents.has(Contents::TWO_BASELINES) {
            AlignmentLines::new(Some(values[VALUES - 2]), last)
        } else {
            AlignmentLines::new(last, last)
        }
    }

    #[inline]
    pub(super) fn hold_forms(&self) -> HoldForms {
        if !self.contents.get().has(Contents::HOLD) {
            HoldForms::None
        } else if AxisForm::are_sized(self.width.get(), self.height.get()) {
            HoldForms::Sized
        } else {
            HoldForms::WithValues
        }
    }

    #[inline]
    pub(super) fn sized_hold_contains(&self, query: Constraints, size: Size) -> bool {
        let (key, (width, height)) = (self.key(), axes(query));
        self.width
            .get()
            .sized_contains(width, key.width(), size.width)
            && self
                .height
                .get()
                .sized_contains(height, key.height(), size.height)
    }

    #[inline]
    pub(super) fn store_without_hold(
        &self,
        constraints: Constraints,
        measured: &MeasuredNode,
    ) -> bool {
        let Some(key) = Key::of(constraints) else {
            return false;
        };
        let Point { x, y } = measured.offset;
        if x.to_bits() != 0 || y.to_bits() != 0 || measured.own_size != OwnSize::AsSeen {
            return false;
        }
        let mut contents = Contents::default();
        let lines = measured.alignment_lines;
        match (lines.first_baseline(), lines.last_baseline()) {
            (None, None) => {}
            (Some(first), Some(last)) => {
                if first.to_bits() == last.to_bits() {
                    self.values.set([0.0, last]);
                    contents.insert(Contents::ONE_BASELINE);
                } else {
                    self.values.set([first, last]);
                    contents.insert(Contents::TWO_BASELINES);
                }
            }
            _ => return false,
        }
        self.lengths.set([key.width, key.height]);
        self.fixed.set(key.fixed);
        self.contents.set(contents);
        true
    }
}
