use cranpose_ui_graphics::Rect;

use super::{FirstRun, ResolvedComposite};
use crate::{
    retained_pass::RetainedChunkRef,
    scene::{RRectShadowDraw, RunDraw, TextDraw},
    scenes::DrawIndex,
};

pub(super) enum Item<'a> {
    /// A run, the window of its records the segment draws, and its draw
    /// bounds: see [`op_bounds::run_draw_bounds`].
    Run(&'a RunDraw, Option<FirstRun>, Rect),
    Image(DrawIndex),
    /// A text with its logical geometry: see
    /// [`crate::render::text_logical_geometry_for_draw`].
    Text(&'a TextDraw, (Rect, f32)),
    RRectShadow(&'a RRectShadowDraw),
    Composite(&'a ResolvedComposite),
    RetainedChunk(&'a RetainedChunkRef),
}
