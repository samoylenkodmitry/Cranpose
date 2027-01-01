use super::PassSegment;
use crate::render::{DrawSpace, ShapeTurns, TargetRect, ViewportSnap, ViewportUniformParams};

/// One segment's viewport, turn included, and what its shapes and glyphs
/// bind while its items are batched.
#[derive(Clone)]
pub(super) struct SegmentRun<'s, 'a> {
    pub(super) segment: &'a PassSegment<'s>,
    pub(super) viewport: ViewportUniformParams,
    pub(super) binding: SegmentBinding,
    /// What moves the segment's device space into the binding's: whole
    /// pixels for a member of side-by-side segments, else zero.
    pub(super) shift: [f32; 2],
    /// A member's scissor, which its binding leaves to each draw that may
    /// reach past it.
    pub(super) slot: Option<TargetRect>,
    pub(super) turns: ShapeTurns,
    pub(super) snap: ViewportSnap,
}

/// How an arena run's clip applies: see [`PassPrep::arena_clip`].
pub(super) struct ArenaClip {
    pub(super) paint: Option<TargetRect>,
    pub(super) tested: crate::render::SegmentClip,
    pub(super) chunk: Option<TargetRect>,
}

impl ArenaClip {
    // How the clip of `placement`, whose scissor `scissor` gives, applies to a
    // run in no slot: the scissor paints the run. A rounding that no clip
    // above cuts takes none: the shape stage tests its whole rect, keeping
    // no pixel the scissor would cut, and the runs of many rounded layers
    // paint together.
    pub(super) fn unslotted(
        placement: &crate::scene::Placement,
        scissor: impl FnOnce() -> Option<TargetRect>,
        chunk: Option<TargetRect>,
    ) -> Self {
        let paint = Self::unslotted_paint(placement, scissor);
        Self::from_unslotted(placement, paint, ClipHold::Cut, chunk)
    }

    #[inline]
    pub(super) fn unslotted_paint(
        placement: &crate::scene::Placement,
        scissor: impl FnOnce() -> Option<TargetRect>,
    ) -> Option<TargetRect> {
        if placement.clip_rounded() && !placement.rounding_cut() {
            return None;
        }
        scissor()
    }

    #[inline]
    pub(super) fn from_unslotted(
        placement: &crate::scene::Placement,
        paint: Option<TargetRect>,
        hold: ClipHold,
        chunk: Option<TargetRect>,
    ) -> Self {
        let active = paint.filter(|_| matches!(hold, ClipHold::Cut));
        Self {
            paint: active,
            tested: crate::render::SegmentClip::of(placement, paint.is_some()),
            chunk,
        }
    }
}

impl<'s, 'a> SegmentRun<'s, 'a> {
    pub(super) fn new(
        segment: &'a PassSegment<'s>,
        viewport: ViewportUniformParams,
        binding: SegmentBinding,
        (shift, slot): ([f32; 2], Option<TargetRect>),
        turns: ShapeTurns,
    ) -> Self {
        Self {
            segment,
            viewport,
            binding,
            shift,
            slot,
            turns,
            snap: ViewportSnap::of(viewport.offset),
        }
    }

    pub(super) fn member(
        segment: &'a PassSegment<'s>,
        viewport: ViewportUniformParams,
        binding: SegmentBinding,
        turns: ShapeTurns,
    ) -> Self {
        debug_assert!(
            segment.transform.is_identity(),
            "member segments are untransformed"
        );
        debug_assert!(
            segment.offset.iter().all(|value| value.fract() == 0.0),
            "member offsets are whole pixels"
        );
        Self {
            segment,
            viewport,
            binding,
            shift: [-segment.offset[0], -segment.offset[1]],
            slot: segment.scissor,
            turns,
            snap: ViewportSnap::Whole,
        }
    }

    pub(super) fn space(&self) -> DrawSpace {
        DrawSpace {
            viewport: self.viewport,
            scale: self.segment.scale,
        }
    }

    /// The viewport the segment's images draw under: a member's are moved
    /// into its binding's space.
    pub(super) fn image_viewport(&self) -> ViewportUniformParams {
        if self.slot.is_some() {
            self.binding.bound
        } else {
            self.viewport
        }
    }
}

/// What a segment's shape and glyph batches bind: its viewport without its
/// turn, which its records and glyphs carry, the slot claimed for that and
/// its scissor. Members side by side bind the target's own space without a
/// scissor: their records and glyphs carry their offsets.
#[derive(Clone, Copy)]
pub(super) struct SegmentBinding {
    pub(super) uniform_slot: usize,
    pub(super) bound: ViewportUniformParams,
    pub(super) scissor: Option<(u32, u32, u32, u32)>,
}

#[derive(Clone, Copy)]
pub(super) enum ClipHold {
    Cut,
    Held,
}
