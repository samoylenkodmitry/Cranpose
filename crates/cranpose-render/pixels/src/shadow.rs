//! Shadows of a raster scene: a blurred round rect, the part of it that
//! shows and the brush that paints it.

use cranpose_render_common::layer_shadow::{
    FlatRun, ShadowRRect, ShadowRamp, ShadowRowKey, pixel_centre,
};
use cranpose_ui_graphics::{BlendMode, Brush, Color, Point, Rect};

use crate::{rounded_box::RoundedBox, scene::shifted};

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

    // The coverage of a row of pixels from the column `first` on, whose
    // centres lie at `y`: one coverage for the run that it returns, and in
    // `out` that of the pixels beside the run.
    pub(crate) fn row_coverage(&self, first: i32, y: f32, out: &mut [f32]) -> FlatRun {
        let blurred = self.blurred.row_coverage(first, y, self.ramp, out);
        let (shape, inner) = match &self.part {
            ShadowPart::Whole => return blurred,
            ShadowPart::Outside(shape) => (shape, false),
            ShadowPart::LeftOf(shape) => (shape, true),
        };
        let whole = shape.whole_places(first, out.len(), y);
        let flat = if inner {
            let start = whole.start.max(blurred.places.start);
            FlatRun {
                places: start..whole.end.min(blurred.places.end).max(start),
                coverage: 1.0 - blurred.coverage,
            }
        } else {
            FlatRun {
                places: whole,
                coverage: 0.0,
            }
        };
        out[blurred.places].fill(blurred.coverage);
        for side in flat.beside(out.len()) {
            for (coverage, place) in out[side.clone()].iter_mut().zip(side) {
                let held = shape.coverage(pixel_centre(first, place), y);
                *coverage = if inner {
                    held * (1.0 - *coverage)
                } else {
                    *coverage * (1.0 - held)
                };
            }
        }
        flat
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
