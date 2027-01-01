// Compile-time builder for constant chains of built-in plain modifiers.
//
// `#[composable]` rewrites pure constant chains into `const` values built here
// when every element fits in [`Packed`], turning a thread-local table lookup
// into a 32-byte copy from read-only data.

use cranpose_ui_graphics::float::is_finite_positive;
use cranpose_ui_layout::Alignment;

use super::{
    Color, EdgeInsets, Modifier, RoundedCornerShape, Size,
    packed::{CornerSpec, FillAxis, Packed, PaddingSpec, Plain, SizeSpec},
};
use crate::modifier_nodes::{AlignmentElement, SizeElement};

#[derive(Clone, Copy)]
enum ConstState {
    Empty,
    Packed(Packed),
    Overflow,
}

/// Compile-time builder used by `#[composable]` for constant plain modifier chains.
#[doc(hidden)]
#[derive(Clone, Copy)]
pub struct __ConstModifier(ConstState);

impl __ConstModifier {
    /// Starts an empty constant modifier chain.
    pub const fn empty() -> Self {
        Self(ConstState::Empty)
    }

    const fn push(self, plain: &Plain) -> Self {
        match self.0 {
            ConstState::Empty => Self(ConstState::Packed(Packed::single(plain))),
            ConstState::Packed(mut packed) => {
                if packed.try_push(plain) {
                    Self(ConstState::Packed(packed))
                } else {
                    Self(ConstState::Overflow)
                }
            }
            ConstState::Overflow => Self(ConstState::Overflow),
        }
    }

    /// Finishes the constant chain if it fit in inline packed storage.
    pub const fn into_modifier(self) -> Option<Modifier> {
        match self.0 {
            ConstState::Empty => Some(Modifier::empty()),
            ConstState::Packed(packed) => Some(Modifier::from_const_packed(packed)),
            ConstState::Overflow => None,
        }
    }

    /// Packs `Modifier::align`.
    pub const fn align(self, alignment: Alignment) -> Self {
        self.push(&Plain::Alignment(AlignmentElement::box_alignment(
            alignment,
        )))
    }

    /// Packs `Modifier::background`.
    pub const fn background(self, color: Color) -> Self {
        self.push(&Plain::Background(color))
    }

    /// Packs `Modifier::clip_to_bounds`.
    pub const fn clip_to_bounds(self) -> Self {
        self.push(&Plain::ClipToBounds)
    }

    /// Packs `Modifier::fill_max_height`.
    pub const fn fill_max_height(self) -> Self {
        self.fill_max_height_fraction(1.0)
    }

    /// Packs `Modifier::fill_max_height_fraction`.
    pub const fn fill_max_height_fraction(self, fraction: f32) -> Self {
        self.push(&Plain::Fill(FillAxis::Height, clamp_fraction(fraction)))
    }

    /// Packs `Modifier::fill_max_size`.
    pub const fn fill_max_size(self) -> Self {
        self.fill_max_size_fraction(1.0)
    }

    /// Packs `Modifier::fill_max_size_fraction`.
    pub const fn fill_max_size_fraction(self, fraction: f32) -> Self {
        self.push(&Plain::Fill(FillAxis::Size, clamp_fraction(fraction)))
    }

    /// Packs `Modifier::fill_max_width`.
    pub const fn fill_max_width(self) -> Self {
        self.fill_max_width_fraction(1.0)
    }

    /// Packs `Modifier::fill_max_width_fraction`.
    pub const fn fill_max_width_fraction(self, fraction: f32) -> Self {
        self.push(&Plain::Fill(FillAxis::Width, clamp_fraction(fraction)))
    }

    /// Packs `Modifier::height`.
    pub const fn height(self, height: f32) -> Self {
        self.push(&Plain::Size(SizeSpec::Height(height)))
    }

    /// Packs `Modifier::height_in`.
    pub const fn height_in(self, min: f32, max: f32) -> Self {
        self.push(&Plain::Size(SizeSpec::Full(SizeElement::with_constraints(
            None,
            None,
            const_bound(min),
            const_bound(max),
            true,
        ))))
    }

    /// Packs `Modifier::offset`.
    pub const fn offset(self, x: f32, y: f32) -> Self {
        self.push(&Plain::Offset {
            x,
            y,
            rtl_aware: true,
        })
    }

    /// Packs `Modifier::padding`.
    pub const fn padding(self, p: f32) -> Self {
        self.push(&Plain::Padding(PaddingSpec::Uniform(p)))
    }

    /// Packs `Modifier::padding_each`.
    pub const fn padding_each(self, left: f32, top: f32, right: f32, bottom: f32) -> Self {
        self.push(&Plain::Padding(PaddingSpec::Each(
            EdgeInsets::from_components(left, top, right, bottom),
        )))
    }

    /// Packs `Modifier::padding_horizontal`.
    pub const fn padding_horizontal(self, horizontal: f32) -> Self {
        self.push(&Plain::Padding(PaddingSpec::Symmetric {
            horizontal,
            vertical: 0.0,
        }))
    }

    /// Packs `Modifier::padding_symmetric`.
    pub const fn padding_symmetric(self, horizontal: f32, vertical: f32) -> Self {
        self.push(&Plain::Padding(PaddingSpec::Symmetric {
            horizontal,
            vertical,
        }))
    }

    /// Packs `Modifier::padding_vertical`.
    pub const fn padding_vertical(self, vertical: f32) -> Self {
        self.push(&Plain::Padding(PaddingSpec::Symmetric {
            horizontal: 0.0,
            vertical,
        }))
    }

    /// Packs `Modifier::required_height`.
    pub const fn required_height(self, height: f32) -> Self {
        self.push(&Plain::Size(SizeSpec::Full(SizeElement::with_constraints(
            None,
            None,
            Some(height),
            Some(height),
            false,
        ))))
    }

    /// Packs `Modifier::required_size`.
    pub const fn required_size(self, size: Size) -> Self {
        self.push(&Plain::Size(SizeSpec::Full(SizeElement::with_constraints(
            Some(size.width),
            Some(size.width),
            Some(size.height),
            Some(size.height),
            false,
        ))))
    }

    /// Packs `Modifier::required_width`.
    pub const fn required_width(self, width: f32) -> Self {
        self.push(&Plain::Size(SizeSpec::Full(SizeElement::with_constraints(
            Some(width),
            Some(width),
            None,
            None,
            false,
        ))))
    }

    /// Packs `Modifier::rounded_corner_shape`.
    pub const fn rounded_corner_shape(self, shape: RoundedCornerShape) -> Self {
        self.push(&Plain::Corner(CornerSpec::Shape(shape)))
    }

    /// Packs `Modifier::rounded_corners`.
    pub const fn rounded_corners(self, radius: f32) -> Self {
        self.push(&Plain::Corner(CornerSpec::Uniform(radius)))
    }

    /// Packs `Modifier::size`.
    pub const fn size(self, size: Size) -> Self {
        self.push(&Plain::Size(SizeSpec::Exact(size.width, size.height)))
    }

    /// Packs `Modifier::size_in`.
    pub const fn size_in(self, min: Size, max: Size) -> Self {
        self.push(&Plain::Size(SizeSpec::Full(SizeElement::with_constraints(
            const_bound(min.width),
            const_bound(max.width),
            const_bound(min.height),
            const_bound(max.height),
            true,
        ))))
    }

    /// Packs `Modifier::size_points`.
    pub const fn size_points(self, width: f32, height: f32) -> Self {
        self.push(&Plain::Size(SizeSpec::Exact(width, height)))
    }

    /// Packs `Modifier::weight`.
    pub const fn weight(self, weight: f32) -> Self {
        self.push(&Plain::Weight { weight, fill: true })
    }

    /// Packs `Modifier::width`.
    pub const fn width(self, width: f32) -> Self {
        self.push(&Plain::Size(SizeSpec::Width(width)))
    }

    /// Packs `Modifier::width_in`.
    pub const fn width_in(self, min: f32, max: f32) -> Self {
        self.push(&Plain::Size(SizeSpec::Full(SizeElement::with_constraints(
            const_bound(min),
            const_bound(max),
            None,
            None,
            true,
        ))))
    }
}

const fn clamp_fraction(fraction: f32) -> f32 {
    if fraction < 0.0 {
        0.0
    } else if fraction > 1.0 {
        1.0
    } else {
        fraction
    }
}

const fn const_bound(value: f32) -> Option<f32> {
    if is_finite_positive(value) {
        Some(value)
    } else {
        None
    }
}
