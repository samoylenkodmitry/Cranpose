//! Shadow configuration models used by drop/inner shadow modifiers.

use crate::{BlendMode, Brush, Color, Density, Dp, Point};

/// Density-independent offset for shadows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DpOffset {
    /// Horizontal distance, positive to the right.
    pub x: Dp,
    /// Vertical distance, positive downward.
    pub y: Dp,
}

impl DpOffset {
    /// Creates an offset from a horizontal and a vertical distance.
    pub const fn new(x: Dp, y: Dp) -> Self {
        Self { x, y }
    }

    /// An offset of zero in both directions.
    pub const ZERO: Self = Self {
        x: Dp(0.0),
        y: Dp(0.0),
    };

    /// Converts both components to pixels at `density`.
    pub fn to_px(self, density: Density) -> Point {
        Point::new(self.x.to_px(density).0, self.y.to_px(density).0)
    }
}

impl Default for DpOffset {
    fn default() -> Self {
        Self::ZERO
    }
}

/// Static shadow configuration.
///
/// This mirrors Compose's static `Shadow` object where radius/spread/offset
/// are provided in density-independent units. A [`ShadowScope`] takes the same
/// numbers: a draw scope measures in dp, and the renderer applies the density.
#[derive(Clone, Debug, PartialEq)]
pub struct Shadow {
    /// Blur radius. Negative values count as 0.
    pub radius: Dp,
    /// Growth of the shadow shape before blurring. Negative values shrink it.
    pub spread: Dp,
    /// Shift of the shadow relative to the element.
    pub offset: DpOffset,
    /// Shadow color, used when `brush` is `None`.
    pub color: Color,
    /// Paint for the shadow, used instead of `color` when set.
    pub brush: Option<Brush>,
    /// Opacity from 0.0 to 1.0. A value of 0.0 or less draws no shadow.
    pub alpha: f32,
    /// How the shadow combines with what is already drawn.
    pub blend_mode: BlendMode,
    /// Knocks the unoffset, unspread shape out of the shadow silhouette
    /// before blurring, leaving shadow only OUTSIDE the element. Required
    /// for translucent surfaces (glass): a backdrop-sampling material must
    /// not refract its own shadow.
    pub cutout: bool,
}

impl Default for Shadow {
    fn default() -> Self {
        Self {
            radius: Dp(0.0),
            spread: Dp(0.0),
            offset: DpOffset::ZERO,
            color: Color::BLACK,
            brush: None,
            alpha: 1.0,
            blend_mode: BlendMode::SrcOver,
            cutout: false,
        }
    }
}

impl Shadow {
    /// The shadow as a draw scope draws it.
    pub fn to_scope(&self) -> ShadowScope {
        ShadowScope {
            radius: self.radius.0,
            spread: self.spread.0,
            offset: Point::new(self.offset.x.0, self.offset.y.0),
            color: self.color,
            brush: self.brush.clone(),
            alpha: self.alpha,
            blend_mode: self.blend_mode,
            cutout: self.cutout,
        }
    }
}

/// Shadow scope used by block-based APIs, in the units of the draw scope: dp.
#[derive(Clone, Debug, PartialEq)]
pub struct ShadowScope {
    /// Blur radius. Negative values count as 0.0.
    pub radius: f32,
    /// Growth of the shadow shape before blurring. Negative values shrink it.
    pub spread: f32,
    /// Shift of the shadow relative to the element.
    pub offset: Point,
    /// Shadow color, used when `brush` is `None`.
    pub color: Color,
    /// Paint for the shadow, used instead of `color` when set.
    pub brush: Option<Brush>,
    /// Opacity from 0.0 to 1.0. A value of 0.0 or less draws no shadow.
    pub alpha: f32,
    /// How the shadow combines with what is already drawn.
    pub blend_mode: BlendMode,
    /// See [`Shadow::cutout`]: knock the element's own shape out of the
    /// silhouette so the shadow exists only outside it.
    pub cutout: bool,
}

impl Default for ShadowScope {
    fn default() -> Self {
        Self {
            radius: 0.0,
            spread: 0.0,
            offset: Point::ZERO,
            color: Color::BLACK,
            brush: None,
            alpha: 1.0,
            blend_mode: BlendMode::SrcOver,
            cutout: false,
        }
    }
}

#[cfg(test)]
#[path = "tests/shadow_tests.rs"]
mod tests;
