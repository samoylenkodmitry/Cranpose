//! What `#[composable]` compares of the variables that a modifier's closure
//! captured.
//!
//! The macro writes `(&Captured(&x)).kept()` for each captured `x`. Method
//! lookup takes [`Compared`] first, which only a type that is `Copy` and
//! `PartialEq` has. For any other type it borrows once more and finds
//! [`Uncompared`].

use std::any::Any;

use cranpose_foundation::{lazy::LazyListState, text::TextFieldState};
use cranpose_ui_graphics::{Color, CornerRadii, Dp, Point, Rect, RoundedCornerShape, Size, Sp};

use crate::{PagerState, ScrollState, widgets::wear::WearScalingListState};

/// A captured variable.
pub struct Captured<'a, T>(pub &'a T);

/// The copy that is compared for a captured value.
pub trait Compared {
    /// The type of the captured value.
    type Value: PartialEq + 'static;

    /// A copy of the captured value.
    fn kept(&self) -> Kept<Self::Value>;
}

impl<T: Copy + PartialEq + 'static> Compared for Captured<'_, T> {
    type Value = T;

    fn kept(&self) -> Kept<T> {
        Kept(*self.0)
    }
}

/// A copy of a captured value. It equals another one when a closure with
/// either value draws the same.
pub struct Kept<T>(T);

impl<T: PartialEq + 'static> PartialEq for Kept<T> {
    fn eq(&self, other: &Self) -> bool {
        match (float_bits(&self.0), float_bits(&other.0)) {
            (Some(bits), Some(others)) => bits == others,
            _ => !reads_unobserved(&self.0) && self.0 == other.0,
        }
    }
}

// The bits of a value that consists of floats. Two zeros of other signs are
// equal floats, and they can draw other pictures. A NaN equals no float.
fn float_bits<T: Any>(value: &T) -> Option<[u64; 4]> {
    let value: &dyn Any = value;
    let parts = |parts: [f32; 4]| Some(parts.map(|part| u64::from(part.to_bits())));
    if let Some(value) = value.downcast_ref::<f64>() {
        return Some([value.to_bits(), 0, 0, 0]);
    }
    if let Some(&value) = value.downcast_ref::<f32>() {
        return parts([value, 0.0, 0.0, 0.0]);
    }
    if let Some(&Dp(value)) = value.downcast_ref() {
        return parts([value, 0.0, 0.0, 0.0]);
    }
    if let Some(&Sp(value)) = value.downcast_ref() {
        return parts([value, 0.0, 0.0, 0.0]);
    }
    if let Some(&Color(red, green, blue, alpha)) = value.downcast_ref() {
        return parts([red, green, blue, alpha]);
    }
    if let Some(&Point { x, y }) = value.downcast_ref() {
        return parts([x, y, 0.0, 0.0]);
    }
    if let Some(&Size { width, height }) = value.downcast_ref() {
        return parts([width, height, 0.0, 0.0]);
    }
    if let Some(value) = value.downcast_ref::<Rect>() {
        return parts([value.x, value.y, value.width, value.height]);
    }
    let radii = value
        .downcast_ref::<CornerRadii>()
        .copied()
        .or_else(|| Some(value.downcast_ref::<RoundedCornerShape>()?.radii()))?;
    parts([
        radii.top_left,
        radii.top_right,
        radii.bottom_right,
        radii.bottom_left,
    ])
}

// Whether `value` is a handle to content that a draw reads and no one
// observes, such as the extent of a scroller. Two equal handles hold the same
// content, and that content may have changed since the last draw.
fn reads_unobserved<T: Any>(value: &T) -> bool {
    let value: &dyn Any = value;
    value.is::<ScrollState>()
        || value.is::<LazyListState>()
        || value.is::<PagerState>()
        || value.is::<TextFieldState>()
        || value.is::<WearScalingListState>()
}

/// Stands for a captured value that cannot be compared. It differs from
/// every other one.
pub struct Changed;

impl PartialEq for Changed {
    fn eq(&self, _: &Self) -> bool {
        false
    }
}

/// The stand-in for a captured value that has no [`Compared`].
pub trait Uncompared {
    /// A value that differs from every other one.
    fn kept(&self) -> Changed {
        Changed
    }
}

impl<T> Uncompared for &Captured<'_, T> {}
