// What a frame draws in place of what compiles, and which of its pixels
// may show it.

use cranpose_ui_graphics::RenderEffect;
use smallvec::SmallVec;

use super::{BatchedEffect, FrameExecutor, PendingBackdrop, StandInMark, shader_tail};
use crate::{
    effect_renderer::{CompositeSampleMode, ShaderPrograms},
    frame_graph::FrameCommandRecorder,
    pending_pipelines::{PendingPipeline, RetainedPixels},
    shader_cache::{LastLook, ShaderPipelineCache},
};

#[expect(
    clippy::multiple_inherent_impl,
    reason = "stand-in steps in their file"
)]
impl<C: FrameCommandRecorder> FrameExecutor<'_, '_, C> {
    // The pixels drawn since `mark`.
    pub(super) fn retained_pixels_since(&self, mark: StandInMark) -> RetainedPixels {
        self.renderer.retained_pixels_since(mark)
    }

    // The pixels of the frame's pages so far, and of the window pixels
    // they keep: a backdrop holds them.
    pub(super) fn page_retained_pixels(&self) -> RetainedPixels {
        let drawn = self.retained_pixels_since(self.stand_ins_at_start);
        if drawn.is_interim() {
            drawn
        } else if self.renderer.pipelines.stand_ins.kept() {
            RetainedPixels::any_landing()
        } else {
            RetainedPixels::Final
        }
    }

    // Whether `effect` over a `source_size` source draws without waiting for a
    // pipeline to compile. When it does not, what it misses is queued and the
    // frame draws a stand-in.
    pub(super) fn effect_draws_now(
        &mut self,
        effect: &RenderEffect,
        source_size: (u32, u32),
    ) -> bool {
        self.effect_draws_with((effect, ShaderPrograms::Own), source_size)
    }

    fn effect_draws_with(
        &mut self,
        effect: (&RenderEffect, ShaderPrograms),
        source_size: (u32, u32),
    ) -> bool {
        let renderer = &mut *self.renderer;
        let mut missing: SmallVec<[PendingPipeline; 2]> = SmallVec::new();
        let ready = renderer.effect_renderer.effect_ready_or_pending(
            &renderer.device,
            effect,
            source_size,
            &mut |pending| missing.push(pending),
        );
        if !ready {
            renderer
                .pipelines
                .note_placeholder_deps(&renderer.frame_stats, &missing);
        }
        ready
    }

    fn shader_cache(&mut self) -> &mut ShaderPipelineCache {
        &mut self.renderer.effect_renderer.shader_cache
    }

    pub(super) fn backdrop_draws_now(&mut self, item: &mut PendingBackdrop<'_>) -> bool {
        let size = item.capture_rect.pixel_size();
        if self.effect_is_heavy(item.effect, size) {
            item.heavy = true;
            item.batched = None;
        }
        let last = item.node_id.map_or(LastLook::Unfit, |node| {
            self.shader_cache().last_look(node, item.effect)
        });
        let own = if last == LastLook::Covers {
            ShaderPrograms::OwnAfterLastLook
        } else {
            ShaderPrograms::Own
        };
        let mut draws = self.effect_draws_with((item.effect, own), size);
        if let Some(node) = item.node_id {
            if draws && last != LastLook::Same {
                self.shader_cache().note_drawn_by(node, item.effect);
            } else if !draws && last == LastLook::Covers {
                self.shader_cache().draw_in_last_look(node, item.effect);
                draws = self.effect_draws_with((item.effect, ShaderPrograms::OfLastLook), size);
            }
        }
        if !draws && let Some(sample_mode) = result_blit_sampling(item) {
            let renderer = &*self.renderer;
            renderer.effect_renderer.await_result_blit(
                &renderer.device,
                sample_mode,
                item.rounded_mask,
                &mut |blit| renderer.pipelines.note_left_out(blit),
            );
        }
        draws
    }
}

// How the blit of a backdrop's finished effect samples it: a batched blur
// stays at its reduced size. None for a shader that draws the backdrop itself.
fn result_blit_sampling(item: &PendingBackdrop<'_>) -> Option<CompositeSampleMode> {
    match item.batched {
        Some(BatchedEffect::Blur(_)) => Some(CompositeSampleMode::Linear),
        Some(BatchedEffect::Shader(_) | BatchedEffect::BlurThenShader(..)) => None,
        None => shader_tail(item.effect)
            .is_none_or(|(_, shader)| !item.composites_tail(shader))
            .then_some(CompositeSampleMode::Nearest),
    }
}
