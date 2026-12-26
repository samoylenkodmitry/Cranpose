use cranpose_ui_graphics::Rect;

use super::{FirstRun, ResolvedComposite};
use crate::{
    retained_pass::RetainedChunkRef,
    scene::{Placement, RRectShadowDraw, RunDraw, SolidFillDraw, TextDraw},
    scenes::DrawIndex,
};

#[derive(Clone, Copy)]
pub(super) enum ShapeItem<'a> {
    Run(&'a RunDraw),
    Solid(&'a SolidFillDraw),
}

impl<'a> ShapeItem<'a> {
    #[inline]
    pub(super) fn placement(self) -> &'a Placement {
        match self {
            Self::Run(run) => &run.placement,
            Self::Solid(fill) => &fill.placement,
        }
    }

    #[inline]
    pub(super) fn bounds(self) -> Rect {
        match self {
            Self::Run(run) => run.bounds,
            Self::Solid(fill) => fill.bounds(),
        }
    }

    #[inline]
    pub(super) fn record_count(self) -> u32 {
        match self {
            Self::Run(run) => run.record_count(),
            Self::Solid(_) => 1,
        }
    }

    #[inline]
    pub(super) fn holds_only_rects(self) -> bool {
        match self {
            Self::Run(run) => run.holds_only_rects(),
            Self::Solid(_) => true,
        }
    }

    #[inline]
    pub(super) fn as_run(self) -> Option<&'a RunDraw> {
        match self {
            Self::Run(run) => Some(run),
            Self::Solid(_) => None,
        }
    }

    #[inline]
    pub(super) fn arena_accepts(self, renderer: &crate::render::GpuRenderer, open: usize) -> bool {
        match self {
            Self::Run(run) => renderer.arena_accepts(open, run),
            Self::Solid(_) => renderer.arena_accepts_solid(open),
        }
    }
}

pub(super) enum Item<'a> {
    // A shape run or compact solid fill, the window of its records the segment
    // draws, and its draw bounds: see `op_bounds::run_draw_bounds`.
    Run(ShapeItem<'a>, Option<FirstRun>, Rect),
    Image(DrawIndex),
    // A text with its logical geometry: see
    // `crate::render::text_logical_geometry_for_draw`.
    Text(&'a TextDraw, (Rect, f32)),
    RRectShadow(&'a RRectShadowDraw),
    Composite(&'a ResolvedComposite),
    RetainedChunk(&'a RetainedChunkRef),
}
