//! Shadows of a raster scene: a blurred round rect, the part of it that
//! shows and the brush that paints it.

use std::ops::Range;

use cranpose_render_common::{
    layer_shadow::{ShadowRRect, ShadowRamp, ShadowRowKey},
    shape_sdf,
};
use cranpose_ui_graphics::{BlendMode, Brush, Color, CornerRadii, Point, Rect};

use crate::scene::shifted;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct RoundedBox {
    pub rect: Rect,
    pub radii: CornerRadii,
}

impl RoundedBox {
    fn translated(self, dx: f32, dy: f32) -> Self {
        Self {
            rect: self.rect.translate(dx, dy),
            ..self
        }
    }

    // How much of the pixel centred at `x`, `y` the box covers.
    fn coverage(&self, x: f32, y: f32) -> f32 {
        let half = (self.rect.width * 0.5, self.rect.height * 0.5);
        let from_center = Point::new(x - self.rect.x - half.0, y - self.rect.y - half.1);
        let radii = [
            self.radii.top_left,
            self.radii.top_right,
            self.radii.bottom_left,
            self.radii.bottom_right,
        ];
        shape_sdf::coverage_for_distance(shape_sdf::sdf_rounded_rect(from_center, half, radii))
    }

    // What a row whose centres lie at `y` gives the coverage besides x: none
    // along the box's upright sides, where every row takes the same.
    fn row_key(&self, y: f32) -> Option<u32> {
        let radii = &self.radii;
        let above = y - self.rect.y;
        let below = self.rect.y + self.rect.height - y;
        let upright = above >= radii.top_left.max(radii.top_right).max(0.5)
            && below >= radii.bottom_left.max(radii.bottom_right).max(0.5);
        (!upright).then(|| y.to_bits())
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum ShadowPart {
    Whole,
    // What lies outside the box that casts it.
    Outside(RoundedBox),
    // An inner shadow: what the blurred round rect leaves of a box.
    LeftOf(RoundedBox),
}

/// The coverage of a shadow, pixel by pixel.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ShadowShape {
    pub blurred: ShadowRRect,
    pub ramp: ShadowRamp,
    pub part: ShadowPart,
}

impl ShadowShape {
    pub(crate) fn bounds(&self) -> Rect {
        match self.part {
            ShadowPart::Whole | ShadowPart::Outside(_) => self.blurred.covered(),
            ShadowPart::LeftOf(shape) => shape.rect,
        }
    }

    pub(crate) fn translated(self, dx: f32, dy: f32) -> Self {
        Self {
            blurred: self.blurred.translated(dx, dy),
            part: match self.part {
                ShadowPart::Whole => ShadowPart::Whole,
                ShadowPart::Outside(caster) => ShadowPart::Outside(caster.translated(dx, dy)),
                ShadowPart::LeftOf(shape) => ShadowPart::LeftOf(shape.translated(dx, dy)),
            },
            ..self
        }
    }

    // Rows with equal keys take equal coverage at every x.
    pub(crate) fn row_key(&self, y: f32) -> (ShadowRowKey, Option<u32>) {
        let part = match &self.part {
            ShadowPart::Whole => None,
            ShadowPart::Outside(shape) | ShadowPart::LeftOf(shape) => shape.row_key(y),
        };
        (self.blurred.row_key(y), part)
    }

    /// The coverage at the centres of the pixels `columns` of the row whose
    /// centres lie at `y`, into `out`.
    pub(crate) fn row_coverage(&self, columns: Range<i32>, y: f32, out: &mut [f32]) {
        self.blurred
            .row_coverage(columns.clone(), y, self.ramp, out);
        let shape = match &self.part {
            ShadowPart::Whole => return,
            ShadowPart::Outside(shape) | ShadowPart::LeftOf(shape) => shape,
        };
        let inner = matches!(self.part, ShadowPart::LeftOf(_));
        for (coverage, column) in out.iter_mut().zip(columns) {
            let held = shape.coverage(column as f32 + 0.5, y);
            *coverage = if inner {
                held * (1.0 - *coverage)
            } else {
                *coverage * (1.0 - held)
            };
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ShadowDraw {
    pub shape: ShadowShape,
    pub brush: Brush,
    // The area a gradient of `brush` is laid out in.
    pub brush_area: Rect,
    pub blend_mode: BlendMode,
    pub snap_anchor: Option<Point>,
    pub clip: Option<Rect>,
}

impl ShadowDraw {
    /// One pass of an elevation shadow.
    pub(crate) fn elevation(shadow: ShadowRRect, color: Color, clip: Option<Rect>) -> Self {
        Self {
            shape: ShadowShape {
                blurred: shadow,
                ramp: ShadowRamp::Elevation,
                part: ShadowPart::Whole,
            },
            brush: Brush::Solid(color),
            brush_area: shadow.covered(),
            blend_mode: BlendMode::SrcOver,
            snap_anchor: None,
            clip,
        }
    }

    pub(crate) fn translated(&self, dx: f32, dy: f32) -> Self {
        Self {
            shape: self.shape.translated(dx, dy),
            brush: self.brush.clone(),
            brush_area: self.brush_area.translate(dx, dy),
            snap_anchor: self.snap_anchor.map(|anchor| shifted(anchor, dx, dy)),
            clip: None,
            ..*self
        }
    }
}
