use cranpose_ui_graphics::Rect;

use super::{
    PassItems, PassPrep, PassScratch, PassSegment, PassSegments, SegmentBinding, SegmentRun, Texts,
    segment_viewport_rect,
};
use crate::{
    frame_graph::FrameCommandRecorder,
    geometry::SegmentTransform,
    render::{GpuRenderer, ShapeTurns, ViewportUniformParams},
};

// A segment of a shared pass, resolved once for all its turns, and the logical
// rect against which its draws are judged.
pub(super) struct Member<'s> {
    segment: PassSegment<'s>,
    viewport_rect: Rect,
}

#[expect(clippy::multiple_inherent_impl, reason = "shared passes in their file")]
impl<'s, C: FrameCommandRecorder> PassPrep<'_, 's, C> {
    // Draws side-by-side atlas members in lockstep under one shared binding.
    #[inline(never)]
    pub(super) fn members(
        &mut self,
        renderer: &mut GpuRenderer,
        members: PassSegments<'s>,
        scratch: &mut PassScratch,
    ) -> Result<(), String> {
        let Some(first) = members.first() else {
            return Ok(());
        };
        self.remaining_shape_records = 0;
        let bound = ViewportUniformParams {
            offset: [0.0; 2],
            ..self.viewport_of(&first)
        };
        let binding = self.bind((renderer, scratch), bound, None);
        let turns = ShapeTurns::of(SegmentTransform::Identity, self.mixed_turns);
        let mut resolved = std::mem::take(&mut scratch.members).emptied_for();
        resolved.extend(members.iter().map(|segment| Member {
            viewport_rect: segment_viewport_rect(self.target, &segment),
            segment,
        }));
        let drawn = self.members_in_turns((renderer, scratch), &resolved, (binding, turns));
        scratch.members = resolved.emptied_for();
        drawn
    }

    fn members_in_turns(
        &mut self,
        (renderer, scratch): (&mut GpuRenderer, &mut PassScratch),
        members: &[Member<'s>],
        (binding, turns): (SegmentBinding, ShapeTurns),
    ) -> Result<(), String> {
        let ops = members.iter().map(|member| member.segment.ops.len()).max();
        for op_index in 0..ops.unwrap_or(0) {
            for Member {
                segment,
                viewport_rect,
            } in members
            {
                let Some(&op) = segment.ops.get(op_index) else {
                    continue;
                };
                let run = SegmentRun::member(segment, self.viewport_of(segment), binding, turns);
                if !op.kind().is_image_or_shadow() {
                    let only = op_index..op_index + 1;
                    self.plain_ops((renderer, scratch), only, *viewport_rect, &run)?;
                    continue;
                }
                let window = (op_index == 0)
                    .then(|| segment.first_run_window.clone())
                    .flatten();
                let mut items = PassItems::single_op(
                    segment.scene,
                    op,
                    window,
                    (
                        *viewport_rect,
                        segment.scale,
                        Texts::under(&renderer.ablation),
                    ),
                )
                .peekable();
                self.items(renderer, &mut items, &run, scratch)?;
            }
        }
        Ok(())
    }
}
