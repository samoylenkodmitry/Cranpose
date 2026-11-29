use cranpose_ui_graphics::Rect;

use super::{FirstRun, SegmentRun};
use crate::scene::RunDraw;

// A run of shapes held behind the glyphs and images it overlaps: the item
// and how its segment places it, kept until the held draws are drawn and the
// run joins the chunk after them.
pub(super) struct HeldRun<'s> {
    pub(super) draw: &'s RunDraw,
    pub(super) window: Option<FirstRun>,
    pub(super) bounds: Rect,
    pub(super) run: SegmentRun<'s, 's>,
}

impl<'s> HeldRun<'s> {
    pub(super) fn new(
        (draw, window, bounds): (&'s RunDraw, Option<FirstRun>, Rect),
        run: &SegmentRun<'s, 's>,
    ) -> Self {
        Self {
            draw,
            window,
            bounds,
            run: run.clone(),
        }
    }
}
