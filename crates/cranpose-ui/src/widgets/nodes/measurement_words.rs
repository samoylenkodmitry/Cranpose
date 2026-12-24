//! A measurement in the words that a node's cache keeps in place.

use cranpose_ui_layout::{AlignmentLines, AxisHold, BoundRange, Constraints, ConstraintsHold};

use crate::{
    layout::{MeasuredNode, OwnSize},
    modifier::{Point, Size},
};

// The constraints of one axis.
#[derive(Clone, Copy)]
struct AxisBounds {
    min: f32,
    max: f32,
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
    UpToValue,
    AtSize,
    AtKey,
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

    const fn of(min: MinForm, max: MaxForm) -> Self {
        Self(min as u8 | (max as u8) << MAX_FORM_SHIFT)
    }

    #[inline]
    fn min(self) -> MinForm {
        match self.0 & ((1 << MAX_FORM_SHIFT) - 1) {
            0 => MinForm::UpToSize,
            1 => MinForm::UpToValue,
            2 => MinForm::AtSize,
            3 => MinForm::AtKey,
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
}

const VALUES: usize = 3;

// The values that the forms of a hold name, in the order in which they name
// them.
#[derive(Clone, Copy, Default)]
struct Values {
    values: [f32; VALUES],
    len: usize,
}

impl Values {
    // `None` when no room is left.
    #[inline]
    fn push(&mut self, value: f32) -> Option<()> {
        *self.values.get_mut(self.len)? = value;
        self.len += 1;
        Some(())
    }

    #[inline]
    fn next(&mut self) -> f32 {
        let value = self.values[self.len];
        self.len += 1;
        value
    }

    #[inline]
    fn push_axis(&mut self, hold: AxisHold, key: AxisBounds, size: f32) -> Option<AxisForm> {
        let BoundRange { low, high } = hold.min;
        let min = if low == f32::NEG_INFINITY {
            if high == size {
                MinForm::UpToSize
            } else {
                self.push(high)?;
                MinForm::UpToValue
            }
        } else if low != high {
            return None;
        } else if high == key.min {
            MinForm::AtKey
        } else if high == size {
            MinForm::AtSize
        } else {
            self.push(high)?;
            MinForm::AtValue
        };
        let BoundRange { low, high } = hold.max;
        let max = if high == f32::INFINITY && low == size {
            MaxForm::FromSize
        } else if low == high {
            if high == key.max {
                MaxForm::AtKey
            } else {
                self.push(high)?;
                MaxForm::AtValue
            }
        } else if low == size {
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

    #[inline]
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
    size_of::<MeasurementWords>() == 24,
    "MeasurementWords stays 24 B"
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
        let mut values = Values::default();
        let Some(width) = values.push_axis(hold.width, key.width(), size.width) else {
            return false;
        };
        let Some(height) = values.push_axis(hold.height, key.height(), size.height) else {
            return false;
        };
        if values.len > 0 {
            if values.len + self.baselines() > VALUES {
                return false;
            }
            self.values[..values.len].copy_from_slice(&values.values[..values.len]);
        }
        self.width = width;
        self.height = height;
        self.contents.insert(Contents::HOLD);
        true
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
    pub(super) fn alignment_lines(self) -> AlignmentLines {
        let last = Some(self.values[VALUES - 1]);
        match self.baselines() {
            0 => AlignmentLines::default(),
            1 => AlignmentLines::new(last, last),
            _ => AlignmentLines::new(Some(self.values[VALUES - 2]), last),
        }
    }

    #[inline]
    pub(super) fn key(self) -> Key {
        let [width, height] = self.lengths;
        Key {
            width,
            height,
            fixed: self.fixed,
        }
    }

    // The measurement under `key`, which it holds for. A form names a bound
    // of the key only where the hold has that value alone, so it reads the
    // same under either.
    #[inline]
    pub(super) fn moved_to(self, key: Key) -> Self {
        Self {
            lengths: [key.width, key.height],
            fixed: key.fixed,
            ..self
        }
    }

    // The measurement for its key alone.
    pub(super) fn without_hold(mut self) -> Self {
        self.contents.0 &= !(Contents::HOLD.0 | Contents::COLD_HOLD.0);
        self
    }

    #[inline]
    pub(super) fn hold(self, size: Size) -> Option<ConstraintsHold> {
        if !self.contents.has(Contents::HOLD) {
            return None;
        }
        let mut values = Values {
            values: self.values,
            len: 0,
        };
        let key = self.key();
        Some(ConstraintsHold {
            width: values.next_axis(self.width, key.width(), size.width),
            height: values.next_axis(self.height, key.height(), size.height),
        })
    }

    // Whether the measurement of `size` holds for `query`.
    #[inline]
    pub(super) fn holds_for(self, query: Constraints, size: Size) -> bool {
        if !self.contents.has(Contents::HOLD) {
            return false;
        }
        let mut values = Values {
            values: self.values,
            len: 0,
        };
        let key = self.key();
        values
            .next_axis(self.width, key.width(), size.width)
            .contains(query.min_width, query.max_width)
            && values
                .next_axis(self.height, key.height(), size.height)
                .contains(query.min_height, query.max_height)
    }
}
