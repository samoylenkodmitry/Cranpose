// The offset modifiers, by points and by fractions of the content's size:
// their elements.

use cranpose_foundation::{
    Constraints, InvalidationKind, Measurable, ModifierNodeContext, NodeCapabilities, PlainElement,
    PlainLayout, PlainLayoutFns, PrepareAt, Size,
};
use cranpose_ui_layout::{LayoutDirection, round_to_px};

use super::measure_pass_through;
use crate::modifier::Point;

/// Element that offsets its content by a fixed (x, y) amount.
///
/// Matches Kotlin: `OffsetElement` in foundation-layout/src/commonMain/kotlin/androidx/compose/foundation/layout/Offset.kt
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OffsetElement {
    x: f32,
    y: f32,
    flags: u32,
}

// A right-to-left layout direction mirrors `x`.
const RTL_AWARE: u32 = 1;
// A coordinator mirrored the offset for its direction and put it on the
// device pixels of its density already: see `PlainLayout::prepared`.
const PLACED: u32 = 1 << 1;

impl OffsetElement {
    /// Creates an element that moves content by `x` and `y`, in logical pixels. With `rtl_aware`
    /// set, a right-to-left layout direction mirrors `x`.
    pub fn new(x: f32, y: f32, rtl_aware: bool) -> Self {
        Self {
            x,
            y,
            flags: if rtl_aware { RTL_AWARE } else { 0 },
        }
    }

    /// Returns the offset in logical pixels as a layout of `direction` applies it: `x` mirrored
    /// when the element is RTL aware and the direction is right-to-left.
    pub fn offset(&self, direction: LayoutDirection) -> Point {
        Point {
            x: if self.rtl_aware() && direction.is_rtl() {
                -self.x
            } else {
                self.x
            },
            y: self.y,
        }
    }

    /// Returns whether a right-to-left layout direction mirrors `x`.
    pub fn rtl_aware(&self) -> bool {
        self.flags & RTL_AWARE != 0
    }

    // Where the element places its content: on a whole device pixel of
    // `at`'s density, where Compose's `OffsetNode` places it.
    pub(crate) fn placed(&self, at: PrepareAt) -> Point {
        if self.flags & PLACED != 0 {
            return Point {
                x: self.x,
                y: self.y,
            };
        }
        // Compose rounds `x` to whole pixels before `placeRelative` mirrors
        // the sign for RTL, so an exact half pixel rounds away from zero once
        // mirrored instead of toward zero.
        let x = round_to_px(self.x, at.density);
        Point {
            x: if self.rtl_aware() && at.direction.is_rtl() {
                -x
            } else {
                x
            },
            y: round_to_px(self.y, at.density),
        }
    }

    #[inline]
    pub(crate) fn placed_prepared(&self) -> Point {
        Point {
            x: self.x,
            y: self.y,
        }
    }
}

impl PlainElement for OffsetElement {
    const WORDS: usize = 3;
    const CAPABILITIES: NodeCapabilities = NodeCapabilities::LAYOUT;
    const UPDATE_INVALIDATION: Option<InvalidationKind> = Some(InvalidationKind::Layout);
    const LAYOUT: Option<&'static PlainLayoutFns> = Some(&PlainLayoutFns::of::<Self>());

    #[inline]
    fn to_words(&self, words: &mut [u32]) {
        words.copy_from_slice(&[self.x.to_bits(), self.y.to_bits(), self.flags]);
    }

    #[inline]
    fn from_words(words: &[u32]) -> Self {
        match *words {
            [x, y, flags, ..] => Self {
                x: f32::from_bits(x),
                y: f32::from_bits(y),
                flags,
            },
            _ => Self::new(0.0, 0.0, false),
        }
    }
}

impl PlainLayout for OffsetElement {
    const PREPARES: bool = true;

    fn prepared(self, at: PrepareAt) -> Self {
        let Point { x, y } = self.placed(at);
        Self {
            x,
            y,
            flags: PLACED,
        }
    }

    fn measure_hold(
        &self,
        _density: f32,
        _constraints: Constraints,
        _size: Size,
        wrapped: cranpose_ui_layout::WrappedHold,
    ) -> Option<cranpose_ui_layout::ConstraintsHold> {
        wrapped.hold
    }

    fn measure(
        &self,
        context: &mut dyn ModifierNodeContext,
        measurable: &dyn Measurable,
        constraints: Constraints,
    ) -> cranpose_ui_layout::LayoutModifierMeasureResult {
        // An element no coordinator prepared knows no direction.
        let offset = self.placed(PrepareAt {
            density: context.density(),
            direction: LayoutDirection::Ltr,
        });
        measure_pass_through(measurable, constraints, |_| (offset.x, offset.y))
    }

    fn intrinsic_range(
        &self,
        measurable: &dyn Measurable,
        kind: cranpose_foundation::PlainIntrinsic,
        _density: f32,
    ) -> cranpose_ui_layout::HeldIntrinsic {
        measurable.intrinsic_range(kind)
    }
}

/// Element that offsets its content by a fraction of its own measured size.
///
/// There is no direct Jetpack Compose modifier equivalent; Compose's slide
/// transitions receive the measured size through a lambda instead. This
/// element backs `slide_in_vertically` / `slide_out_vertically` in
/// `AnimatedVisibility`, where the offset is expressed as a fraction of the
/// content height.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FractionalOffsetElement {
    x_fraction: f32,
    y_fraction: f32,
}

impl FractionalOffsetElement {
    /// Creates an element that moves its content by `x_fraction` of its own width and
    /// `y_fraction` of its own height.
    pub fn new(x_fraction: f32, y_fraction: f32) -> Self {
        Self {
            x_fraction,
            y_fraction,
        }
    }

    #[inline]
    pub(crate) fn offset_for(self, size: Size) -> Point {
        Point {
            x: self.x_fraction * size.width,
            y: self.y_fraction * size.height,
        }
    }
}

impl PlainElement for FractionalOffsetElement {
    const WORDS: usize = 2;
    const CAPABILITIES: NodeCapabilities = NodeCapabilities::LAYOUT;
    const UPDATE_INVALIDATION: Option<InvalidationKind> = Some(InvalidationKind::Layout);
    const LAYOUT: Option<&'static PlainLayoutFns> = Some(&PlainLayoutFns::of::<Self>());

    #[inline]
    fn to_words(&self, words: &mut [u32]) {
        words.copy_from_slice(&[self.x_fraction.to_bits(), self.y_fraction.to_bits()]);
    }

    #[inline]
    fn from_words(words: &[u32]) -> Self {
        match *words {
            [x, y, ..] => Self::new(f32::from_bits(x), f32::from_bits(y)),
            _ => Self::new(0.0, 0.0),
        }
    }
}

impl PlainLayout for FractionalOffsetElement {
    fn measure_hold(
        &self,
        _density: f32,
        _constraints: Constraints,
        _size: Size,
        wrapped: cranpose_ui_layout::WrappedHold,
    ) -> Option<cranpose_ui_layout::ConstraintsHold> {
        wrapped.hold
    }

    fn measure(
        &self,
        _context: &mut dyn ModifierNodeContext,
        measurable: &dyn Measurable,
        constraints: Constraints,
    ) -> cranpose_ui_layout::LayoutModifierMeasureResult {
        measure_pass_through(measurable, constraints, |size| {
            (self.x_fraction * size.width, self.y_fraction * size.height)
        })
    }

    fn intrinsic_range(
        &self,
        measurable: &dyn Measurable,
        kind: cranpose_foundation::PlainIntrinsic,
        _density: f32,
    ) -> cranpose_ui_layout::HeldIntrinsic {
        measurable.intrinsic_range(kind)
    }
}
