use cranpose_ui_graphics::Rect;

use super::{
    FirstRun, PassSegment, ResolvedComposite, SegmentBinding, SegmentRun, batch::CompositeSlot,
    item::ShapeItem,
};
use crate::render::{ShapeTurns, TargetRect, ViewportSnap, ViewportUniformParams};

// How the segment of a held draw places it, kept until the draw goes down.
struct HeldPlace<'s> {
    segment: PassSegment<'s>,
    viewport: ViewportUniformParams,
    binding: SegmentBinding,
    shift: [f32; 2],
    slot: Option<TargetRect>,
    turns: ShapeTurns,
    snap: ViewportSnap,
}

impl<'s> HeldPlace<'s> {
    fn of(run: &SegmentRun<'s, '_>) -> Self {
        Self {
            segment: run.segment.clone(),
            viewport: run.viewport,
            binding: run.binding,
            shift: run.shift,
            slot: run.slot,
            turns: run.turns,
            snap: run.snap,
        }
    }

    fn as_run(&self) -> SegmentRun<'s, '_> {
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

// A run of shapes held behind the glyphs and images it overlaps: the item
// and how its segment places it, kept until the held draws are drawn and the
// run joins the chunk after them.
pub(super) struct HeldRun<'s> {
    pub(super) draw: ShapeItem<'s>,
    pub(super) window: Option<FirstRun>,
    pub(super) bounds: Rect,
    place: HeldPlace<'s>,
}

impl<'s> HeldRun<'s> {
    pub(super) fn new(
        (draw, window, bounds): (ShapeItem<'s>, Option<FirstRun>, Rect),
        run: &SegmentRun<'s, '_>,
    ) -> Self {
        Self {
            draw,
            window,
            bounds,
            place: HeldPlace::of(run),
        }
    }

    pub(super) fn as_run(&self) -> SegmentRun<'s, '_> {
        self.place.as_run()
    }
}

// A layer's composite held over the draws it overlaps.
pub(super) struct HeldLayer<'s> {
    pub(super) composite: &'s ResolvedComposite,
    pub(super) slot: CompositeSlot,
    pub(super) scissor: Option<TargetRect>,
    place: HeldPlace<'s>,
}

impl<'s> HeldLayer<'s> {
    pub(super) fn new(
        (composite, slot, scissor): (&'s ResolvedComposite, CompositeSlot, Option<TargetRect>),
        run: &SegmentRun<'s, '_>,
    ) -> Self {
        Self {
            composite,
            slot,
            scissor,
            place: HeldPlace::of(run),
        }
    }

    pub(super) fn as_run(&self) -> SegmentRun<'s, '_> {
        self.place.as_run()
    }
}
