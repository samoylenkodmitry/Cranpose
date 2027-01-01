//! The gradients of a recorder: their lists as the app gave them, beside the
//! tables that the shaders read.

use std::sync::Arc;

use super::{
    BRUSH_KIND_LINEAR, BRUSH_KIND_RADIAL, BRUSH_KIND_SWEEP, BrushRecord, GradientStopRecord,
    NO_EXPLICIT_STOPS, ShapeRecorder,
};
use crate::{
    Brush, Color, ScopeBrush, TileMode,
    brush::{resolved_point, resolved_radius},
    float::same_bits,
};

// A gradient's colours and stop positions.
#[derive(Clone, Debug)]
pub(super) struct GradientLists {
    pub(super) colors: Arc<[Color]>,
    pub(super) stops: Option<Arc<[f32]>>,
}

impl GradientLists {
    // Whether they are the lists of `gradient` themselves, as those of a clone
    // of one brush are.
    fn are_of(&self, gradient: &Gradient<'_>) -> bool {
        Arc::ptr_eq(&self.colors, gradient.colors)
            && match (&self.stops, gradient.stops) {
                (Some(own), Some(stops)) => Arc::ptr_eq(own, stops),
                (None, None) => true,
                _ => false,
            }
    }
}

// Where a gradient to intern comes from.
#[derive(Clone, Copy)]
pub(super) enum GradientSource<'a> {
    Brush(ScopeBrush<'a>),
    Gradient(&'a Gradient<'a>),
}

// What the tables hold of a gradient brush.
#[derive(Clone, Copy)]
pub(super) struct Gradient<'a> {
    kind: u32,
    tile_mode: u32,
    params: [f32; 4],
    pub(super) colors: &'a Arc<[Color]>,
    stops: Option<&'a Arc<[f32]>>,
}

impl<'a> Gradient<'a> {
    // `None` for a solid colour. The points are places, as the tables hold
    // them.
    #[inline]
    pub(super) fn of(ScopeBrush { brush, area }: ScopeBrush<'a>) -> Option<Self> {
        let (kind, tile_mode, params, colors, stops) = match brush {
            Brush::Solid(_) => return None,
            Brush::LinearGradient {
                colors,
                stops,
                start,
                end,
                tile_mode,
            } => {
                let (start, end) = (resolved_point(*start, area), resolved_point(*end, area));
                let params = [start.x, start.y, end.x, end.y];
                (BRUSH_KIND_LINEAR, *tile_mode, params, colors, stops)
            }
            Brush::RadialGradient {
                colors,
                stops,
                center,
                radius,
                tile_mode,
            } => {
                let center = resolved_point(*center, area);
                let params = [center.x, center.y, resolved_radius(*radius, area), 0.0];
                (BRUSH_KIND_RADIAL, *tile_mode, params, colors, stops)
            }
            Brush::SweepGradient {
                colors,
                stops,
                center,
            } => {
                let center = resolved_point(*center, area);
                let params = [center.x, center.y, 0.0, 0.0];
                (BRUSH_KIND_SWEEP, TileMode::Clamp, params, colors, stops)
            }
        };
        Some(Self {
            kind,
            tile_mode: tile_mode as u32,
            params,
            colors,
            stops: stops.as_ref(),
        })
    }
}

// The colour row of a record: a solid brush's own colour, or the first of a
// gradient.
#[inline]
pub(super) fn color_row(colors: &[Color]) -> [f32; 4] {
    let first = colors.first().copied().unwrap_or(Color(0.0, 0.0, 0.0, 0.0));
    [first.0, first.1, first.2, first.3]
}

#[expect(clippy::multiple_inherent_impl, reason = "one file per concern")]
impl ShapeRecorder {
    // The brush handle and the colour row of a path that `brush` fills.
    pub(super) fn intern_path_brush(&mut self, brush: ScopeBrush<'_>) -> (u32, [f32; 4]) {
        match Gradient::of(brush) {
            Some(gradient) => self.intern_path_gradient(&gradient),
            None => self.intern_brush(brush),
        }
    }

    // The same for the brush that `handle` names in `source`.
    pub(super) fn intern_brush_of(&mut self, source: &Self, handle: u32) -> u32 {
        let Some(index) = (handle as usize).checked_sub(1) else {
            return 0;
        };
        let (brush, lists) = (
            &source.tables.brushes()[index],
            &source.gradient_lists[index],
        );
        self.intern_path_gradient(&Gradient {
            kind: brush.kind,
            tile_mode: brush.tile_mode,
            params: brush.params,
            colors: &lists.colors,
            stops: lists.stops.as_ref(),
        })
        .0
    }

    // A gradient that comes again right after itself keeps its handle, so its
    // paths can share a record.
    fn intern_path_gradient(&mut self, gradient: &Gradient<'_>) -> (u32, [f32; 4]) {
        if self.ends_with(gradient) {
            let handle = self.tables.brushes().len() as u32;
            (handle, color_row(gradient.colors))
        } else {
            self.intern_gradient(GradientSource::Gradient(gradient))
        }
    }

    // Whether `gradient` is the one interned last.
    fn ends_with(&self, gradient: &Gradient<'_>) -> bool {
        self.gradient_lists
            .last()
            .is_some_and(|last| last.are_of(gradient))
            && self.tables.brushes().last().is_some_and(|last| {
                (last.kind, last.tile_mode) == (gradient.kind, gradient.tile_mode)
                    && same_bits(last.params, gradient.params)
            })
    }

    // Returns the handle of `gradient`.
    pub(super) fn push_gradient(&mut self, gradient: Gradient<'_>) -> u32 {
        let Gradient {
            kind,
            tile_mode,
            params,
            colors,
            stops,
        } = gradient;
        let tables = self.tables_mut().gradients_mut();
        let stop_start = tables.stops.len() as u32;
        let count = colors.len();
        let positions = stops.filter(|values| values.len() == count);
        let last = count.saturating_sub(1).max(1) as f32;
        tables
            .stops
            .extend(colors.iter().enumerate().map(|(index, color)| {
                let position = positions.map_or(index as f32 / last, |values| values[index]);
                GradientStopRecord {
                    color: [color.0, color.1, color.2, color.3],
                    position: [position, 0.0, 0.0, 0.0],
                }
            }));
        let (explicit_start, explicit_len) = match stops {
            Some(values) => {
                let start = tables.explicit_stops.len() as u32;
                tables.explicit_stops.extend_from_slice(values);
                (start, values.len() as u32)
            }
            None => (0, NO_EXPLICIT_STOPS),
        };
        let record = BrushRecord {
            kind,
            tile_mode,
            stop_start,
            stop_count: count as u32,
            params,
            explicit_start,
            explicit_len,
            reserved: [0; 2],
        };
        tables.brushes.push(record);
        let handle = tables.brushes.len() as u32;
        self.gradient_lists.push(GradientLists {
            colors: Arc::clone(colors),
            stops: stops.cloned(),
        });
        handle
    }
}
