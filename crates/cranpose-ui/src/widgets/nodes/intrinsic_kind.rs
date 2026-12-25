//! Intrinsic measurement query kinds for layout nodes.

use std::hash::{Hash, Hasher};

/// Selects which intrinsic size of a node to query, together with the size on the other axis.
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
    #[inline]
    pub(crate) fn is_width(self) -> bool {
        matches!(self, Self::MinWidth(_) | Self::MaxWidth(_))
    }

    #[inline]
    pub(crate) fn cross(self) -> f32 {
        match self {
            Self::MinWidth(value)
            | Self::MaxWidth(value)
            | Self::MinHeight(value)
            | Self::MaxHeight(value) => value,
        }
    }

    #[inline]
    pub(crate) fn with_cross(self, cross: f32) -> Self {
        match self {
            Self::MinWidth(_) => Self::MinWidth(cross),
            Self::MaxWidth(_) => Self::MaxWidth(cross),
            Self::MinHeight(_) => Self::MinHeight(cross),
            Self::MaxHeight(_) => Self::MaxHeight(cross),
        }
    }

    fn discriminant(&self) -> u8 {
        match self {
            Self::MinWidth(_) => 0,
            Self::MaxWidth(_) => 1,
            Self::MinHeight(_) => 2,
            Self::MaxHeight(_) => 3,
        }
    }

    fn value_bits(&self) -> u32 {
        match self {
            Self::MinWidth(value)
            | Self::MaxWidth(value)
            | Self::MinHeight(value)
            | Self::MaxHeight(value) => value.to_bits(),
        }
    }
}

impl PartialEq for IntrinsicKind {
    fn eq(&self, other: &Self) -> bool {
        self.discriminant() == other.discriminant() && self.value_bits() == other.value_bits()
    }
}

impl Eq for IntrinsicKind {}

impl Hash for IntrinsicKind {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.discriminant().hash(state);
        self.value_bits().hash(state);
    }
}
