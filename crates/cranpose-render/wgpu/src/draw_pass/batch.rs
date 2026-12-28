use cranpose_ui_graphics::BlendMode;

use super::{
    PassScratch, PassSegment, ResolvedComposite, pass_segment::PassSegments, tracked_pass::DrawKind,
};
use crate::{
    effect_renderer::{PreparedCompositeDraw, PreparedProjectiveComposite, PreparedShaderDraw},
    idle_pool::FrameScratch,
    instant_triangles::InstantDraw,
    render::{PassDepth, RunStage, StoreRunBatch, TargetRect},
    retained_pass::RetainedChunkKey,
    run_store::RunDrawCall,
    scissor::{intersect_scissors, intersect_target_rects},
};

#[derive(Clone, Copy, Debug)]
pub(super) enum RetainedSource {
    Cached(RetainedChunkKey),
    Pending(usize),
}

pub(super) struct RetainedShapesBatch {
    pub(super) source: RetainedSource,
    pub(super) subchunk: usize,
    pub(super) uniform_slot: usize,
    pub(super) draws: std::ops::Range<usize>,
    pub(super) interiors: Option<std::ops::Range<usize>>,
    pub(super) scissor: Option<(u32, u32, u32, u32)>,
    pub(super) clip: Option<(u32, u32, u32, u32)>,
}

pub(super) struct RetainedGlyphsBatch {
    pub(super) source: RetainedSource,
    pub(super) draws: std::ops::Range<usize>,
    pub(super) cmds: std::ops::Range<usize>,
    pub(super) uniform_slot: usize,
    pub(super) scissor: Option<(u32, u32, u32, u32)>,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct CompositeSlot {
    segment: u32,
    composite: u32,
}

impl CompositeSlot {
    #[inline]
    pub(super) fn begin(
        scratch: &mut PassScratch,
        segment_index: usize,
        segment: &PassSegment<'_>,
    ) {
        if !segment.composites.is_empty() {
            scratch.current_segment = u32::try_from(segment_index).unwrap_or(u32::MAX);
            scratch.next_composite = 0;
        }
    }

    #[inline]
    pub(super) fn next(
        scratch: &mut PassScratch,
        composites: &[ResolvedComposite],
        composite: &ResolvedComposite,
    ) -> Result<Self, String> {
        let start = scratch.next_composite as usize;
        let index = if composites
            .get(start)
            .is_some_and(|candidate| std::ptr::eq(candidate, composite))
        {
            start
        } else {
            Self::find_after(composites, start, composite)?
        };
        let composite_index = u32::try_from(index).map_err(|_| Self::index_overflow())?;
        scratch.next_composite = composite_index.saturating_add(1);
        Ok(Self {
            segment: scratch.current_segment,
            composite: composite_index,
        })
    }

    #[cold]
    #[inline(never)]
    fn find_after(
        composites: &[ResolvedComposite],
        start: usize,
        composite: &ResolvedComposite,
    ) -> Result<usize, String> {
        let rest = composites
            .get(start..)
            .ok_or_else(|| "composite cursor out of bounds".to_string())?;
        let offset = rest
            .iter()
            .position(|candidate| std::ptr::eq(candidate, composite))
            .ok_or_else(|| "composite missing from current segment".to_string())?;
        Ok(start + offset)
    }

    #[cold]
    #[inline(never)]
    fn index_overflow() -> String {
        "composite index exceeds u32".to_string()
    }

    #[inline]
    pub(super) fn bind_group(self, segments: PassSegments<'_>) -> Result<&wgpu::BindGroup, String> {
        segments
            .composites_at(self.segment as usize)
            .and_then(|composites| composites.get(self.composite as usize))
            .and_then(|composite| composite.source.cached_bind_group())
            .ok_or_else(Self::missing_bind_group)
    }

    #[cold]
    #[inline(never)]
    fn missing_bind_group() -> String {
        "prepared composite missing cached texture bind group".to_string()
    }
}

pub(super) enum Batch {
    StoreRun {
        batch: StoreRunBatch,
        scissor: Option<(u32, u32, u32, u32)>,
    },
    /// Draws of an arena chunk, as ranges of the pass's arena draws: the
    /// ones it paints here, and on the batch that closes the chunk, every
    /// draw of the chunk, whose opaque interiors go down together.
    Arena {
        chunk: usize,
        uniform_slot: usize,
        paint: std::ops::Range<usize>,
        interiors: Option<std::ops::Range<usize>>,
        scissor: Option<(u32, u32, u32, u32)>,
        /// The scissor the painted draws' unturned clip puts on them.
        clip: Option<(u32, u32, u32, u32)>,
    },
    Images {
        cmds: std::ops::Range<usize>,
        blend_mode: BlendMode,
        uniform_slot: usize,
        scissor: Option<(u32, u32, u32, u32)>,
    },
    Glyphs {
        cmds: std::ops::Range<usize>,
        uniform_slot: usize,
        scissor: Option<(u32, u32, u32, u32)>,
    },
    Shadows {
        instances: std::ops::Range<u32>,
        uniform_slot: usize,
        scissor: Option<(u32, u32, u32, u32)>,
        // The pixels they can colour, or `None` for any.
        reach: Option<TargetRect>,
    },
    Composite(CompositeSlot, PreparedCompositeDraw),
    Shader(CompositeSlot, PreparedShaderDraw),
    Projective(CompositeSlot, PreparedProjectiveComposite),
    Instant(Option<CompositeSlot>, InstantDraw),
    RetainedShapes(u32),
    RetainedGlyphs(u32),
}

impl Batch {
    #[inline]
    pub(super) fn composite_slot(&self) -> Option<CompositeSlot> {
        match self {
            Self::Composite(slot, _) | Self::Shader(slot, _) | Self::Projective(slot, _) => {
                Some(*slot)
            }
            Self::Instant(slot, _) => *slot,
            _ => None,
        }
    }

    // A rect that holds all of its pixels, or `None` for one that may draw
    // anywhere.
    pub(super) fn reach(&self, cmds: PassCmds<'_>) -> Option<TargetRect> {
        match self {
            Self::StoreRun { scissor, .. }
            | Self::Arena { scissor, .. }
            | Self::Images { scissor, .. }
            | Self::Glyphs { scissor, .. } => *scissor,
            Self::Shadows { scissor, reach, .. } => intersect_scissors(*scissor, *reach).flatten(),
            Self::Composite(_, draw) => draw.reach,
            Self::Instant(_, draw) => draw.scissor,
            Self::RetainedShapes(index) => cmds.retained_shapes[*index as usize].scissor,
            Self::RetainedGlyphs(index) => cmds.retained_glyphs[*index as usize].scissor,
            Self::Shader(..) | Self::Projective(..) => None,
        }
    }

    pub(super) fn kind(&self) -> DrawKind {
        match self {
            Self::StoreRun { .. } | Self::Arena { .. } | Self::RetainedShapes(_) => {
                DrawKind::Shapes
            }
            Self::Images { .. } => DrawKind::Images,
            Self::Glyphs { .. } | Self::RetainedGlyphs(_) => DrawKind::Glyphs,
            Self::Shadows { .. } => DrawKind::Shadows,
            Self::Composite(..) | Self::Shader(..) | Self::Projective(..) => DrawKind::Layers,
            Self::Instant(..) => DrawKind::StandIns,
        }
    }
}

/// The scissor a shape batch's `stage` draws under: the batch's, and for its
/// paint only the pixels its unturned clip keeps, `None` when none are left.
/// The interiors keep the batch's: their pipeline cuts each to its clip.
pub(super) fn stage_scissor(
    scissor: TargetRect,
    clip: Option<TargetRect>,
    stage: RunStage,
) -> Option<TargetRect> {
    match (stage, clip) {
        (RunStage::Paint, Some(clip)) => intersect_target_rects(scissor, clip),
        _ => Some(scissor),
    }
}

// A batch of run draw calls: the uniform slot and scissor they draw under,
// the calls, the stage they draw and the meshes a call falls back to while
// its pipeline compiles, with the depth buffer or not.
#[derive(Clone, Copy)]
pub(crate) struct RunCalls<'a> {
    pub(crate) uniform_slot: usize,
    pub(crate) draws: &'a [RunDrawCall],
    pub(crate) scissor: (u32, u32, u32, u32),
    pub(crate) stage: RunStage,
    pub(crate) meshes: Option<(crate::mesh_fallback::RunMeshes<'a>, PassDepth)>,
}

/// The commands a pass's batches draw ranges of.
#[derive(Clone, Copy)]
pub(super) struct PassCmds<'a> {
    pub(super) images: &'a [crate::render::ImageDrawCmd],
    pub(super) glyphs: &'a [crate::render::GlyphDrawCmd],
    pub(super) arena: &'a [RunDrawCall],
    /// The pass's fallback triangles: the index range of each of `arena`'s
    /// draws that takes one, and the chunks the indices count in.
    pub(super) meshes: &'a crate::mesh_fallback::PassMeshes,
    pub(super) retained_shapes: &'a [RetainedShapesBatch],
    pub(super) retained_glyphs: &'a [RetainedGlyphsBatch],
}

impl<'a> PassCmds<'a> {
    pub(super) fn from_scratch(scratch: &'a PassScratch) -> Self {
        Self {
            images: &scratch.images.cmds,
            glyphs: &scratch.glyph_cmds,
            arena: &scratch.arena_draws,
            meshes: &scratch.meshes,
            retained_shapes: &scratch.retained_shapes,
            retained_glyphs: &scratch.retained_glyphs,
        }
    }
}

pub(super) fn side_by_side_groups(
    segments: PassSegments<'_>,
) -> impl Iterator<Item = (usize, PassSegments<'_>)> {
    let mut base = 0;
    let total = segments.len();
    std::iter::from_fn(move || {
        if base >= total {
            return None;
        }
        let start = base;
        let first_member = segments.is_member_at(start);
        base += 1;
        if first_member {
            while base < total && segments.is_member_at(base) {
                base += 1;
            }
        }
        Some((start, segments.slice(start..base)))
    })
}

#[inline]
pub(super) fn reserve_single_batch(batches: &mut FrameScratch<Batch>, segment: &PassSegment<'_>) {
    let planned = 1 + segment.composites.len();
    batches.note_len(planned);
    if planned > batches.capacity() {
        batches.reserve(planned);
    }
}

#[inline]
pub(super) fn reserve_planned_batches(
    batches: &mut FrameScratch<Batch>,
    segments: PassSegments<'_>,
) {
    let planned = segments.len()
        + segments
            .iter()
            .map(|segment| segment.composites.len())
            .sum::<usize>();
    batches.note_len(planned);
    if planned > batches.capacity() {
        batches.reserve(planned);
    }
}

/// Draws each glyph batch's retained runs after its shared quads, and its
/// labels one kind, turned or upright, at a time, where their order allows:
/// see [`crate::render::defer_retained_glyph_runs`] and
/// [`crate::render::group_glyph_kinds`].
#[inline]
pub(super) fn group_glyph_batches(batches: &[Batch], scratch: &mut PassScratch) {
    if scratch.glyph_cmds.is_empty() {
        return;
    }
    for batch in batches {
        if let Batch::Glyphs { cmds, .. } = batch {
            let cmds = &mut scratch.glyph_cmds[cmds.clone()];
            let shared = crate::render::defer_retained_glyph_runs(cmds, &mut scratch.glyph_moved);
            crate::render::group_glyph_kinds(&mut cmds[..shared], &mut scratch.glyph_moved);
        }
    }
}
