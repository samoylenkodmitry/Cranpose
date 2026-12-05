use super::{
    GpuRenderer, ImageTextures, OutputMode, OutputStep, RendererPipelines, ViewportUniforms,
    text_resources::TextResources,
};
use crate::{
    frame_graph::{FrameCommandRecorder, TextureRegionCopy},
    frame_packet::SceneMotion,
    glyph_run_arena::GlyphRunArena,
    gpu_stats::FrameStats,
};

// What a frame's draws upload through: the pipelines whose layouts and
// samplers new bindings use, the viewport uniforms a draw claims a slot in,
// and the queue and stats a texture's upload goes through.
pub(crate) struct FrameUploads<'a> {
    pub(super) pipelines: &'a RendererPipelines,
    pub(super) uniforms: &'a mut ViewportUniforms,
    pub(super) queue: &'a wgpu::Queue,
    pub(super) stats: &'a mut FrameStats,
}

// The renderer's parts a draw of text or an image borrows apart: the text
// caches, the image textures and what their uploads go through.
pub(crate) struct DrawParts<'a> {
    pub(crate) text: &'a mut TextResources,
    pub(crate) images: &'a mut ImageTextures,
    pub(crate) upload: FrameUploads<'a>,
}

#[expect(clippy::multiple_inherent_impl, reason = "frame uploads in their file")]
impl GpuRenderer {
    // Finishes encoding a frame after its layers rendered, or aborts before
    // output conversion and upload staging when a retained chunk missed.
    pub(super) fn finish_encoded_frame<C: FrameCommandRecorder>(
        &mut self,
        recorder: &mut C,
        output: OutputStep<'_>,
        scene_motion: SceneMotion,
    ) -> Result<(), String> {
        if self.retained_miss {
            if recorder.recorded_pass_count() > 0 {
                self.layer_cache.clear_for_memory_pressure();
                self.window_fill = None;
            }
            return Err(String::new());
        }
        match output {
            OutputStep::None => {}
            OutputStep::Convert {
                view: output_view,
                bind_group,
                mode,
            } => {
                match mode {
                    OutputMode::Display => &self.output_converter,
                    OutputMode::Screenshot => &self.screenshot_converter,
                }
                .encode(
                    &self.device,
                    recorder,
                    output_view,
                    bind_group,
                    self.pipelines.adapter_backend,
                    &self.pipelines.recorder,
                );
                recorder.record_pass();
            }
            OutputStep::Copy { from, to } => {
                recorder.copy_texture_region(TextureRegionCopy {
                    source: from,
                    source_origin: [0, 0],
                    dest: to,
                    dest_origin: [0, 0],
                    size: [to.width, to.height],
                });
                // The image takes the copy even when the frame drew nothing.
                recorder.record_pass();
            }
        }
        self.stage_frame_uploads(recorder);
        self.depth_gate.end_frame();
        self.pipelines.end_frame(scene_motion);
        self.viewport_uniforms.uploads.finish_frame();
        self.run_store.finish_frame();
        Ok(())
    }

    // Drops what a frame that submitted nothing left behind: uploads no
    // command reached, and kept outputs no draw filled.
    pub(super) fn drop_unsubmitted_frame(&mut self) {
        self.layer_cache.disk.forget_unsubmitted();
        self.run_store.invalidate_uploads();
        self.retained_chunks.invalidate();
        self.text.glyph_gpu_run_cache.clear();
        self.text.glyph_run_arena = GlyphRunArena::new(self.copy_free);
    }
}
