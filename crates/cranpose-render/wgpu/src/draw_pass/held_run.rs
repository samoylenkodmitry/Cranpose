use cranpose_ui_graphics::Rect;

use super::{FirstRun, PassSegment, SegmentBinding, SegmentRun};
use crate::{
    render::{ShapeTurns, TargetRect, ViewportSnap, ViewportUniformParams},
    scene::RunDraw,
};

// A run of shapes held behind the glyphs and images it overlaps: the item
// and how its segment places it, kept until the held draws are drawn and the
// run joins the chunk after them.
pub(super) struct HeldRun<'s> {
    pub(super) draw: &'s RunDraw,
    pub(super) window: Option<FirstRun>,
    pub(super) bounds: Rect,
    segment: PassSegment<'s>,
    viewport: ViewportUniformParams,
    binding: SegmentBinding,
    shift: [f32; 2],
    slot: Option<TargetRect>,
    turns: ShapeTurns,
    snap: ViewportSnap,
}

impl<'s> HeldRun<'s> {
    pub(super) fn new(
        (draw, window, bounds): (&'s RunDraw, Option<FirstRun>, Rect),
        run: &SegmentRun<'s, '_>,
    ) -> Self {
        Self {
            draw,
            window,
            bounds,
            segment: run.segment.clone(),
            viewport: run.viewport,
            binding: run.binding,
            shift: run.shift,
            slot: run.slot,
            turns: run.turns,
            snap: run.snap,
        }
    }

    pub(super) fn as_run(&self) -> SegmentRun<'s, '_> {
        SegmentRun {
            segment: &self.segment,
            viewport: self.viewport,
            binding: self.binding,
            shift: self.shift,
            slot: self.slot,
            turns: self.turns,
            snap: self.snap,
        }
    }
}
