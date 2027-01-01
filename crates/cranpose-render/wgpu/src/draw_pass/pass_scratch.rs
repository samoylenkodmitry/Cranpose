use super::{
    HeldDraws, SegmentRun,
    batch::{Batch, RetainedGlyphsBatch, RetainedShapesBatch},
    members::Member,
    retained::{PendingRetained, span_held::SpanHeldDraws},
    unpainted::RunPixels,
};
use crate::{
    effect_renderer::TexelLayer,
    idle_pool::{FrameScratch, IDLE_FRAMES},
    instant_triangles::InstantTriangles,
    rrect_shadow::ShadowInstance,
    run_store::RunDrawCall,
    shape_pipelines::PipelineDemand,
};

// Reusable frame-encoding scratch held beside `GpuRenderer` in `FrameSubmit`
// so render passes, window clipping and blur batching borrow their buffers
// disjointly by `&mut` without moving or boxing them per pass.
#[derive(Default)]
pub(crate) struct EncodeScratch {
    pub(crate) pass: PassWindowScratch,
    pub(crate) blur_batch: crate::frame::surface_sources::BlurBatchScratch,
}

impl EncodeScratch {
    pub(crate) fn end_frame(&mut self) {
        self.pass.end_frame();
    }
}

#[derive(Default)]
pub(crate) struct PassWindowScratch {
    pub(crate) pass: PassScratch,
    // The ops of each part of a page drawn in several parts.
    pub(crate) window_cut: super::WindowCut,
}

impl PassWindowScratch {
    pub(crate) fn end_frame(&mut self) {
        self.pass.end_frame();
        self.window_cut.end_frame();
    }
}

#[derive(Default)]
pub(crate) struct PassScratch {
    pub(crate) images: crate::render::ImageBatch,
    pub(crate) glyph_instances: crate::render::GlyphInstances,
    pub(super) glyph_cmds: FrameScratch<crate::render::GlyphDrawCmd>,
    /// Where a glyph batch's draws of one kind wait while it groups them.
    pub(super) glyph_moved: Vec<crate::render::GlyphDrawCmd>,
    pub(super) shadow_instances: FrameScratch<ShadowInstance>,
    pub(super) layers: FrameScratch<TexelLayer>,
    pub(super) arena_draws: FrameScratch<RunDrawCall>,
    pub(super) batches: FrameScratch<Batch>,
    pub(super) pipelines: PipelineDemand,
    pub(super) held: HeldDraws,
    pub(super) members: FrameScratch<Member<'static>>,
    pub(super) unpainted: Vec<RunPixels>,
    pub(crate) meshes: crate::mesh_fallback::PassMeshes,
    pub(super) instant: InstantTriangles,
    pub(super) pending_retained: FrameScratch<PendingRetained>,
    pub(super) retained_shapes: FrameScratch<RetainedShapesBatch>,
    pub(super) retained_glyphs: FrameScratch<RetainedGlyphsBatch>,
    pub(super) span_held: Option<Box<SpanHeldDraws>>,
    pub(super) span_held_used: bool,
    span_held_idle: u64,
    pub(super) retained_miss: bool,
    pub(super) current_segment: u32,
    pub(super) next_composite: u32,
    pub(super) has_composite: bool,
}

/// Where the image draws an item appends start in a pass's scratch.
#[derive(Clone, Copy)]
pub(super) struct ImageMark {
    vertices: usize,
    clips: usize,
    pub(super) cmds: usize,
}

impl PassScratch {
    // Clears what a pass drew last in place, keeping its heap storage.
    pub(super) fn clear(&mut self) {
        self.meshes.clear();
        self.arena_draws.clear();
        self.batches.clear();
        self.images.clear();
        self.glyph_instances.clear();
        self.glyph_cmds.clear();
        self.shadow_instances.clear();
        self.layers.clear();
        self.instant.clear();
        self.pending_retained.clear();
        self.retained_shapes.clear();
        self.retained_glyphs.clear();
        self.retained_miss = false;
        self.current_segment = 0;
        self.next_composite = 0;
        self.has_composite = false;
    }

    // Opens a frame: stand-in triangles keep their storage only while
    // frames lay them.
    pub(crate) fn begin_frame(&mut self) {
        self.meshes.begin_frame();
        self.instant.begin_frame();
    }

    pub(crate) fn end_frame(&mut self) {
        self.images.end_frame();
        self.glyph_instances.end_frame();
        self.glyph_cmds.end_frame();
        self.shadow_instances.end_frame();
        self.layers.end_frame();
        self.arena_draws.end_frame();
        self.batches.end_frame();
        self.pending_retained.end_frame();
        self.retained_shapes.end_frame();
        self.retained_glyphs.end_frame();
        self.held.end_frame();
        self.members.end_frame();
        if std::mem::take(&mut self.span_held_used) {
            self.span_held_idle = 0;
        } else if self.span_held.is_some() {
            self.span_held_idle = self.span_held_idle.saturating_add(1);
            if self.span_held_idle > IDLE_FRAMES {
                self.span_held = None;
                self.span_held_idle = 0;
            }
        }
    }

    pub(super) fn image_mark(&self) -> ImageMark {
        ImageMark {
            vertices: self.images.vertices.len(),
            clips: self.images.clips.len(),
            cmds: self.images.cmds.len(),
        }
    }

    /// Moves the image draws appended since `mark` into a member's binding
    /// space and keeps them within its slot; a segment of its own keeps
    /// them as they are.
    pub(super) fn place_images(&mut self, mark: ImageMark, run: &SegmentRun<'_, '_>) {
        if let Some(slot) = run.slot {
            crate::render::place_image_draws(
                (
                    &mut self.images.vertices[mark.vertices..],
                    &mut self.images.clips[mark.clips..],
                    &mut self.images.cmds[mark.cmds..],
                ),
                run.shift,
                slot,
            );
        }
    }

    /// Moves the glyph quads appended from `instances` on, for the glyph
    /// commands from `cmds` on, into a member's binding space and keeps
    /// the commands within its slot.
    pub(super) fn place_glyphs(
        &mut self,
        (instances, cmds): (usize, usize),
        run: &SegmentRun<'_, '_>,
    ) {
        if let Some(slot) = run.slot {
            self.glyph_instances.shift_plain(instances, run.shift);
            for cmd in &mut self.glyph_cmds[cmds..] {
                cmd.confine(slot);
            }
        }
    }
}
