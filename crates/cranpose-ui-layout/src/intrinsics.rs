//! Intrinsic measurement APIs

use std::hash::{Hash, Hasher};

use crate::{BoundRange, Measurable};

/// Specifies how to size a component based on its intrinsic measurements.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IntrinsicSize {
    /// Use the minimum intrinsic size of the content.
    Min,
    /// Use the maximum intrinsic size of the content.
    Max,
}

/// An intrinsic size together with the cross-axis range over which that size
/// holds unchanged.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HeldIntrinsic {
    /// The measured intrinsic size in logical pixels.
    pub size: f32,
    /// The cross-axis extents for which `size` stays the same.
    pub range: BoundRange,
}

impl HeldIntrinsic {
    /// An intrinsic size that holds for `cross` alone.
    #[inline]
    pub const fn exact(size: f32, cross: f32) -> Self {
        Self {
            size,
            range: BoundRange::exactly(cross),
        }
    }

    /// An intrinsic size that holds for every cross-axis extent.
    #[inline]
    pub const fn any(size: f32) -> Self {
        Self {
            size,
            range: BoundRange::ANY,
        }
    }
}

/// Selects which intrinsic size of a node to query, together with the size on
/// the other axis.
#[derive(Clone, Copy, Debug)]
pub enum IntrinsicKind {
    /// Minimum intrinsic width for the given height, in logical pixels.
    MinWidth(f32),
    /// Maximum intrinsic width for the given height, in logical pixels.
    MaxWidth(f32),
    /// Minimum intrinsic height for the given width, in logical pixels.
    MinHeight(f32),
    /// Maximum intrinsic height for the given width, in logical pixels.
    MaxHeight(f32),
}

impl IntrinsicKind {
    /// Compact discriminant tag (`0..=3`) for cache keys.
    #[inline]
    pub const fn tag(self) -> u8 {
        match self {
            Self::MinWidth(_) => 0,
            Self::MaxWidth(_) => 1,
            Self::MinHeight(_) => 2,
            Self::MaxHeight(_) => 3,
        }
    }

    /// The extent across the axis asked for: the height of a width, the width
    /// of a height.
    #[inline]
    pub const fn cross(self) -> f32 {
        match self {
            Self::MinWidth(value)
            | Self::MaxWidth(value)
            | Self::MinHeight(value)
            | Self::MaxHeight(value) => value,
        }
    }

    /// The same kind asked for at `cross` across its axis.
    #[inline]
    pub const fn at(self, cross: f32) -> Self {
        match self {
            Self::MinWidth(_) => Self::MinWidth(cross),
            Self::MaxWidth(_) => Self::MaxWidth(cross),
            Self::MinHeight(_) => Self::MinHeight(cross),
            Self::MaxHeight(_) => Self::MaxHeight(cross),
        }
    }

    /// Whether a width is asked for, not a height.
    #[inline]
    pub const fn is_width(self) -> bool {
        matches!(self, Self::MinWidth(_) | Self::MaxWidth(_))
    }

    /// This intrinsic size of `measurable`.
    #[inline]
    pub fn of(self, measurable: &dyn Measurable) -> f32 {
        match self {
            Self::MinWidth(height) => measurable.min_intrinsic_width(height),
            Self::MaxWidth(height) => measurable.max_intrinsic_width(height),
            Self::MinHeight(width) => measurable.min_intrinsic_height(width),
            Self::MaxHeight(width) => measurable.max_intrinsic_height(width),
        }
    }

    /// This intrinsic size and valid cross-axis range of `measurable`.
    #[inline]
    pub fn range_of(self, measurable: &dyn Measurable) -> HeldIntrinsic {
        measurable.intrinsic_range(self)
    }

    #[inline]
    fn value_bits(self) -> u32 {
        self.cross().to_bits()
    }
}

impl PartialEq for IntrinsicKind {
    fn eq(&self, other: &Self) -> bool {
        self.tag() == other.tag() && self.value_bits() == other.value_bits()
    }
}

impl Eq for IntrinsicKind {}

impl Hash for IntrinsicKind {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.tag().hash(state);
        self.value_bits().hash(state);
    }
}
