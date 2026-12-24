use cranpose_ui_layout::{AxisHold, BoundRange, Constraints, ConstraintsHold};

use crate::layout::MeasuredNode;

// One axis `min` bound encoded relative to incoming `min` constraint and `size`.
#[derive(Clone, Copy)]
#[repr(u8)]
pub(super) enum CompactMin {
    UpToSize = 0,
    ExactSize = 1,
    ExactConstraintMin = 2,
}

impl CompactMin {
    fn pack(range: BoundRange, min: f32, size: f32) -> Option<Self> {
        if range == BoundRange::up_to(size) {
            Some(Self::UpToSize)
        } else if range == BoundRange::exactly(size) {
            Some(Self::ExactSize)
        } else if range == BoundRange::exactly(min) {
            Some(Self::ExactConstraintMin)
        } else {
            None
        }
    }

    fn from_bits(bits: u8) -> Self {
        match bits {
            0 => Self::UpToSize,
            1 => Self::ExactSize,
            _ => Self::ExactConstraintMin,
        }
    }

    fn unpack(self, min: f32, size: f32) -> BoundRange {
        match self {
            Self::UpToSize => BoundRange::up_to(size),
            Self::ExactSize => BoundRange::exactly(size),
            Self::ExactConstraintMin => BoundRange::exactly(min),
        }
    }

    // Whether the range `unpack` makes contains `value`.
    #[inline]
    fn contains(self, value: f32, min: f32, size: f32) -> bool {
        match self {
            Self::UpToSize => value <= size,
            Self::ExactSize => is(value, size),
            Self::ExactConstraintMin => is(value, min),
        }
    }
}

// One axis `max` bound encoded with at most one extra `f32`.
#[derive(Clone, Copy)]
#[repr(u8)]
enum CompactMaxKind {
    FromSize = 0,
    FromVal = 1,
    SizeToVal = 2,
    ExactVal = 3,
    ExactMax = 4,
}

impl CompactMaxKind {
    fn pack(range: BoundRange, max: f32, size: f32) -> Option<(Self, f32)> {
        if range == BoundRange::from(size) {
            Some((Self::FromSize, 0.0))
        } else if range == BoundRange::exactly(max) {
            Some((Self::ExactMax, 0.0))
        } else if range.high.is_infinite() && range.high.is_sign_positive() {
            Some((Self::FromVal, range.low))
        } else if range.low.to_bits() == size.to_bits() {
            Some((Self::SizeToVal, range.high))
        } else if range.low.to_bits() == range.high.to_bits() {
            Some((Self::ExactVal, range.low))
        } else {
            None
        }
    }

    fn from_bits(bits: u8) -> Self {
        match bits {
            0 => Self::FromSize,
            1 => Self::FromVal,
            2 => Self::SizeToVal,
            3 => Self::ExactVal,
            _ => Self::ExactMax,
        }
    }

    fn unpack(self, max: f32, size: f32, val: f32) -> BoundRange {
        match self {
            Self::FromSize => BoundRange::from(size),
            Self::FromVal => BoundRange::from(val),
            Self::SizeToVal => BoundRange {
                low: size,
                high: val,
            },
            Self::ExactVal => BoundRange::exactly(val),
            Self::ExactMax => BoundRange::exactly(max),
        }
    }

    // Whether the range `unpack` makes contains `value`.
    #[inline]
    fn contains(self, value: f32, max: f32, size: f32, val: f32) -> bool {
        match self {
            Self::FromSize => size <= value,
            Self::FromVal => val <= value,
            Self::SizeToVal => size <= value && value <= val,
            Self::ExactVal => is(value, val),
            Self::ExactMax => is(value, max),
        }
    }
}

// One axis encoded with at most one extra `f32`: either a 0-float `min` with a
// 0-or-1-float `max`, or a 1-float `min` (`up_to(v)` / `exactly(v)`) with a
// 0-float `max` (`from(size)` / `exactly(max)`).
const MIN_UP_TO_VAL_FROM_SIZE: u8 = 20;
const MIN_UP_TO_VAL_EXACT_MAX: u8 = 21;
const MIN_EXACT_VAL_FROM_SIZE: u8 = 22;
const MIN_EXACT_VAL_EXACT_MAX: u8 = 23;

#[derive(Clone, Copy)]
struct CompactAxisSpec {
    kind: u8,
    val: f32,
}

impl CompactAxisSpec {
    fn pack(axis: AxisHold, min: f32, max: f32, size: f32) -> Option<Self> {
        if let Some(min_kind) = CompactMin::pack(axis.min, min, size)
            && let Some((max_kind, val)) = CompactMaxKind::pack(axis.max, max, size)
        {
            return Some(Self {
                kind: (min_kind as u8) | ((max_kind as u8) << 2),
                val,
            });
        }
        let max_is_from_size = axis.max == BoundRange::from(size);
        let max_is_exact_max = !max_is_from_size && axis.max == BoundRange::exactly(max);
        if !max_is_from_size && !max_is_exact_max {
            return None;
        }
        if axis.min.low.is_infinite() && axis.min.low.is_sign_negative() {
            let kind = if max_is_from_size {
                MIN_UP_TO_VAL_FROM_SIZE
            } else {
                MIN_UP_TO_VAL_EXACT_MAX
            };
            return Some(Self {
                kind,
                val: axis.min.high,
            });
        }
        if axis.min.low.to_bits() == axis.min.high.to_bits() {
            let kind = if max_is_from_size {
                MIN_EXACT_VAL_FROM_SIZE
            } else {
                MIN_EXACT_VAL_EXACT_MAX
            };
            return Some(Self {
                kind,
                val: axis.min.low,
            });
        }
        None
    }

    fn is_zero_float(self) -> bool {
        self.kind < MIN_UP_TO_VAL_FROM_SIZE
            && matches!(
                CompactMaxKind::from_bits((self.kind >> 2) & 7),
                CompactMaxKind::FromSize | CompactMaxKind::ExactMax
            )
    }

    fn unpack(self, min: f32, max: f32, size: f32) -> AxisHold {
        match self.kind {
            MIN_UP_TO_VAL_FROM_SIZE => AxisHold {
                min: BoundRange::up_to(self.val),
                max: BoundRange::from(size),
            },
            MIN_UP_TO_VAL_EXACT_MAX => AxisHold {
                min: BoundRange::up_to(self.val),
                max: BoundRange::exactly(max),
            },
            MIN_EXACT_VAL_FROM_SIZE => AxisHold {
                min: BoundRange::exactly(self.val),
                max: BoundRange::from(size),
            },
            MIN_EXACT_VAL_EXACT_MAX => AxisHold {
                min: BoundRange::exactly(self.val),
                max: BoundRange::exactly(max),
            },
            kind => {
                let min_kind = CompactMin::from_bits(kind & 3);
                let max_kind = CompactMaxKind::from_bits((kind >> 2) & 7);
                AxisHold {
                    min: min_kind.unpack(min, size),
                    max: max_kind.unpack(max, size, self.val),
                }
            }
        }
    }

    // Whether the hold `unpack` makes contains `query`: compared as the kind
    // tells, with no hold built.
    #[inline]
    fn contains(self, (min, max): AxisBounds, size: f32, query: AxisBounds) -> bool {
        match self.kind {
            MIN_UP_TO_VAL_FROM_SIZE => query.0 <= self.val && size <= query.1,
            MIN_UP_TO_VAL_EXACT_MAX => query.0 <= self.val && is(query.1, max),
            MIN_EXACT_VAL_FROM_SIZE => is(query.0, self.val) && size <= query.1,
            MIN_EXACT_VAL_EXACT_MAX => is(query.0, self.val) && is(query.1, max),
            kind => {
                CompactMin::from_bits(kind & 3).contains(query.0, min, size)
                    && CompactMaxKind::from_bits((kind >> 2) & 7)
                        .contains(query.1, max, size, self.val)
            }
        }
    }
}

// The constraints of one axis, `min` and `max`.
type AxisBounds = (f32, f32);

// Whether the range that holds `bound` alone contains `value`.
#[inline]
fn is(value: f32, bound: f32) -> bool {
    BoundRange::exactly(bound).contains(value)
}

// Compact encoding of `Option<ConstraintsHold>` relative to `constraints` and
// `measured.size`. Common axis holds fit inline in 16 B with zero allocation.
#[derive(Default)]
pub(super) enum CompactHold {
    #[default]
    None,
    Compact {
        width_kind: u8,
        height_kind: u8,
        width_val: f32,
        height_val: f32,
    },
    BoundedWidth {
        min: CompactMin,
        height_kind: u8,
        max: BoundRange,
        height_val: f32,
    },
    // Padded wrapped text: `width.min = up_to(min_high)` + arbitrary `width.max`
    // + 0-float `height`.
    PaddedWidth {
        height_kind: u8,
        min_high: f32,
        max: BoundRange,
    },
    BoundedHeight {
        width_kind: u8,
        min: CompactMin,
        width_val: f32,
        max: BoundRange,
    },
    General(Box<ConstraintsHold>),
}

const _: () = assert!(
    size_of::<CompactHold>() <= 16,
    "CompactHold stays at most 16 B"
);

impl CompactHold {
    pub(super) fn pack(
        hold: Option<ConstraintsHold>,
        constraints: Constraints,
        measured: MeasuredNode,
        reuse: Option<Box<ConstraintsHold>>,
    ) -> Self {
        let Some(hold) = hold else {
            return Self::None;
        };
        let size = measured.size();
        let width_spec = CompactAxisSpec::pack(
            hold.width,
            constraints.min_width,
            constraints.max_width,
            size.width,
        );
        let height_spec = CompactAxisSpec::pack(
            hold.height,
            constraints.min_height,
            constraints.max_height,
            size.height,
        );
        if let (Some(w), Some(h)) = (width_spec, height_spec) {
            return Self::Compact {
                width_kind: w.kind,
                height_kind: h.kind,
                width_val: w.val,
                height_val: h.val,
            };
        }
        if let Some(h) = height_spec {
            if let Some(min) = CompactMin::pack(hold.width.min, constraints.min_width, size.width) {
                return Self::BoundedWidth {
                    min,
                    height_kind: h.kind,
                    max: hold.width.max,
                    height_val: h.val,
                };
            }
            if h.is_zero_float()
                && hold.width.min.low.is_infinite()
                && hold.width.min.low.is_sign_negative()
            {
                return Self::PaddedWidth {
                    height_kind: h.kind,
                    min_high: hold.width.min.high,
                    max: hold.width.max,
                };
            }
        }
        if let Some(w) = width_spec
            && let Some(min) =
                CompactMin::pack(hold.height.min, constraints.min_height, size.height)
        {
            return Self::BoundedHeight {
                width_kind: w.kind,
                min,
                width_val: w.val,
                max: hold.height.max,
            };
        }
        let mut slot = reuse.unwrap_or_else(|| Box::new(hold));
        *slot = hold;
        Self::General(slot)
    }

    pub(super) fn take_box(&mut self) -> Option<Box<ConstraintsHold>> {
        match std::mem::take(self) {
            Self::General(slot) => Some(slot),
            _ => None,
        }
    }

    pub(super) fn unpack(
        &self,
        constraints: Constraints,
        measured: MeasuredNode,
    ) -> Option<ConstraintsHold> {
        self.unpack_for_size(constraints, measured.size())
    }

    pub(super) fn unpack_for_size(
        &self,
        constraints: Constraints,
        size: crate::modifier::Size,
    ) -> Option<ConstraintsHold> {
        match *self {
            Self::None => None,
            Self::Compact {
                width_kind,
                height_kind,
                width_val,
                height_val,
            } => Some(ConstraintsHold {
                width: CompactAxisSpec {
                    kind: width_kind,
                    val: width_val,
                }
                .unpack(constraints.min_width, constraints.max_width, size.width),
                height: CompactAxisSpec {
                    kind: height_kind,
                    val: height_val,
                }
                .unpack(
                    constraints.min_height,
                    constraints.max_height,
                    size.height,
                ),
            }),
            Self::BoundedWidth {
                min,
                height_kind,
                max,
                height_val,
            } => Some(ConstraintsHold {
                width: AxisHold {
                    min: min.unpack(constraints.min_width, size.width),
                    max,
                },
                height: CompactAxisSpec {
                    kind: height_kind,
                    val: height_val,
                }
                .unpack(
                    constraints.min_height,
                    constraints.max_height,
                    size.height,
                ),
            }),
            Self::PaddedWidth {
                height_kind,
                min_high,
                max,
            } => Some(ConstraintsHold {
                width: AxisHold {
                    min: BoundRange::up_to(min_high),
                    max,
                },
                height: CompactAxisSpec {
                    kind: height_kind,
                    val: 0.0,
                }
                .unpack(
                    constraints.min_height,
                    constraints.max_height,
                    size.height,
                ),
            }),
            Self::BoundedHeight {
                width_kind,
                min,
                width_val,
                max,
            } => Some(ConstraintsHold {
                width: CompactAxisSpec {
                    kind: width_kind,
                    val: width_val,
                }
                .unpack(constraints.min_width, constraints.max_width, size.width),
                height: AxisHold {
                    min: min.unpack(constraints.min_height, size.height),
                    max,
                },
            }),
            Self::General(ref hold) => Some(**hold),
        }
    }

    // Whether the hold, read against `constraints` and `size`, contains
    // `query`, as `ConstraintsHold::contains` tells: the height decodes only
    // when the width holds.
    #[inline]
    pub(super) fn contains(
        &self,
        constraints: Constraints,
        size: crate::modifier::Size,
        query: Constraints,
    ) -> bool {
        let width = (constraints.min_width, constraints.max_width);
        let height = (constraints.min_height, constraints.max_height);
        self.width_contains(width, size.width, (query.min_width, query.max_width))
            && self.height_contains(height, size.height, (query.min_height, query.max_height))
    }

    #[inline]
    fn width_contains(&self, axis: AxisBounds, size: f32, query: AxisBounds) -> bool {
        match *self {
            Self::None => false,
            Self::Compact {
                width_kind: kind,
                width_val: val,
                ..
            }
            | Self::BoundedHeight {
                width_kind: kind,
                width_val: val,
                ..
            } => CompactAxisSpec { kind, val }.contains(axis, size, query),
            Self::BoundedWidth { min, max, .. } => {
                min.contains(query.0, axis.0, size) && max.contains(query.1)
            }
            Self::PaddedWidth { min_high, max, .. } => query.0 <= min_high && max.contains(query.1),
            Self::General(ref hold) => hold.width.contains(query.0, query.1),
        }
    }

    #[inline]
    fn height_contains(&self, axis: AxisBounds, size: f32, query: AxisBounds) -> bool {
        let (kind, val) = match *self {
            Self::None => return false,
            Self::Compact {
                height_kind,
                height_val,
                ..
            }
            | Self::BoundedWidth {
                height_kind,
                height_val,
                ..
            } => (height_kind, height_val),
            Self::PaddedWidth { height_kind, .. } => (height_kind, 0.0),
            Self::BoundedHeight { min, max, .. } => {
                return min.contains(query.0, axis.0, size) && max.contains(query.1);
            }
            Self::General(ref hold) => return hold.height.contains(query.0, query.1),
        };
        CompactAxisSpec { kind, val }.contains(axis, size, query)
    }
}
