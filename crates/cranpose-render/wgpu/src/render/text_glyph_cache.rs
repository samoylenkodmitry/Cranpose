use std::{
    cell::Cell,
    hash::{Hash, Hasher},
    rc::Rc,
};

use cranpose_core::{collections::bounded_lru::BoundedLruCache, hash::default as default_hash};
use cranpose_render_common::text_atlas::{AtlasGlyph, RunInk};
use cranpose_text::Typeface;
use cranpose_ui_graphics::{ImageBitmap, Rect};

use super::{
    DrawSpace, GlyphAtlasEntry, GlyphDrawCmd, GlyphExtent, GlyphInstance, GlyphInstances,
    GlyphQuads, ImageUvRect, TargetRect, TurnedGlyph, ViewportUniformParams,
    draw_rect_is_visible_in_viewport, for_each_visible_glyph,
    glyph_atlas::TextGlyphAtlas,
    glyph_atlas_uv_rect, glyph_cut_edges, glyph_rect_aligned, scissor_rect_for_layer,
    shared_glyph_clip,
    text_item_cache::{
        CachedPlainAlignment, ExactHit, ExactPlainDraw, MAX_EXACT_ORIGIN, TextItemCache,
    },
    text_raster_geometry_at,
};
use crate::{
    glyph_run::{RunGlyphBox, RunGlyphScratch, RunGlyphs},
    glyph_run_arena::GlyphRunSpan,
    gpu_stats::FrameStats,
    rc_slice_pool::RcSlicePool,
    scene::TextDraw,
};

pub(super) const MAX_TEXT_GLYPH_MASK_CACHE_ITEMS: usize = 8192;

// The coverage bytes they hold: every pixel of a 4K screen. All 8192 masks of
// 16 dp text take 5.7 MB at a density of 3 and 0.7 MB at 1; of a title at
// 171 pixels they would take 68 MB.
pub(super) const MAX_TEXT_GLYPH_MASK_CACHE_BYTES: usize = 8 * 1024 * 1024;

/// The fewest text runs the run cache holds. It holds twice the runs the
/// last frame drew when that is more, so a frame never evicts runs the next
/// one draws again; idle runs leave it after `TEXT_GLYPH_RUN_IDLE_FRAMES`.
pub(super) const MIN_TEXT_GLYPH_RUN_CACHE_ITEMS: usize = 1024;

// Short runs enter the run cache at once until it holds this many. Past this
// cap a short run enters on its second sighting. Unique wall labels already
// live in `TextItemCache` by node and skip filling the run cache on frame 0.
pub(super) const DIRECT_ADMIT_TEXT_GLYPH_RUNS: usize = 2048;

pub(super) const RECENT_GLYPH_RUN_KEYS_SLOTS: usize = 8192;

pub(super) const OUTGROWN_GLYPH_RUNS_SLOTS: usize = 16;

pub(super) const MAX_TEXT_GLYPH_GPU_RUN_CACHE_ITEMS: usize = 1024;

/// Frames a text run may go undrawn before its glyphs and quads are freed.
/// Shorter than the shape store's span: a list scrolling at speed leaves
/// several screens of text behind each second, which at 120 frames held 12
/// to 19 MB of GPU quads on a scrolling feed, and the CPU runs, bounded only
/// by their count, held another 4.6 MB of placements and quads.
pub(super) const TEXT_GLYPH_RUN_IDLE_FRAMES: u64 = 30;

/// Frames a retained run's quads stay on the GPU undrawn. Writing a run's
/// quads again costs far less than laying its glyphs out, which the CPU run
/// keeps for [`TEXT_GLYPH_RUN_IDLE_FRAMES`]. On the desktop gauntlet at tier
/// 16, 270 retained runs drew each frame while 30 frames held 650 of them;
/// 8 frames hold 400 and write 25 runs a frame again instead of 16.
pub(super) const TEXT_GLYPH_GPU_RUN_IDLE_FRAMES: u64 = 8;

/// Text runs with at least this many glyphs keep their quads in retained GPU
/// buffers and draw on their own; shorter ones are written into the frame's
/// shared quads each frame, where consecutive runs share a draw.
pub(super) const RETAINED_TEXT_GLYPH_RUN_MIN_QUADS: usize = 64;

fn text_atlas_fallback_diag_enabled() -> bool {
    cranpose_core::DIAGNOSTICS.text_atlas_fallback_diag.is_set()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct TextGlyphRunCacheKey(pub(super) u64);

#[derive(Clone, Copy)]
pub(super) struct CachedTextGlyphQuad {
    pub(super) x: i32,
    pub(super) y: i32,
    pub(super) width: usize,
    pub(super) height: usize,
    pub(super) color: (f32, f32, f32, f32),
    pub(super) uv: ImageUvRect,
}

pub(super) struct CachedTextGlyphRun {
    /// The run's glyphs that draw: zero-sized and transparent ones are left
    /// out when the run is collected.
    pub(super) glyphs: RunGlyphs,
    pub(super) bounds: GlyphRunBounds,
    /// Where each of `glyphs` sits in the atlas at `atlas_generation`. A
    /// glyph's quad is derived from the two as it is drawn, so no glyph is
    /// held twice.
    pub(super) atlas_entries: Option<Rc<[GlyphAtlasEntry]>>,
    pub(super) atlas_generation: u64,
    /// The frame the run last drew in; see [`TEXT_GLYPH_RUN_IDLE_FRAMES`].
    pub(super) last_frame: Cell<u64>,
}

#[derive(Clone, Copy)]
pub(super) enum RunGlyphSource<'a> {
    Cached(&'a RunGlyphs),
    Collected(&'a [AtlasGlyph]),
}

impl RunGlyphSource<'_> {
    #[inline]
    fn box_at(self, index: usize) -> Option<RunGlyphBox> {
        match self {
            Self::Cached(glyphs) => glyphs.box_at(index),
            Self::Collected(glyphs) => glyphs.get(index).map(|glyph| RunGlyphBox {
                x: glyph.x,
                y: glyph.y,
                width: u16::try_from(glyph.width).unwrap_or(u16::MAX),
                height: u16::try_from(glyph.height).unwrap_or(u16::MAX),
                color: glyph.color,
            }),
        }
    }
}

/// A cached run drawn as quads: its glyphs and their atlas entries, each
/// quad derived as it is read.
#[derive(Clone, Copy)]
pub(super) struct GlyphRunQuads<'a> {
    pub(super) glyphs: RunGlyphSource<'a>,
    pub(super) entries: &'a [GlyphAtlasEntry],
    /// One atlas texel's share of the atlas side: see
    /// [`TextGlyphAtlas::texel`].
    pub(super) texel: f32,
    pub(super) bounds: GlyphRunBounds,
}

// The pixels a run's glyphs cover with coverage, from its raster origin:
// the box every consumer of the run's place tests, as the rows and columns
// of a glyph's mask that hold none draw nothing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct GlyphRunBounds {
    pub(super) min: [i32; 2],
    pub(super) max: [i32; 2],
}

impl From<RunInk> for GlyphRunBounds {
    fn from(ink: RunInk) -> Self {
        Self {
            min: ink.min,
            max: ink.max,
        }
    }
}

impl GlyphRunBounds {
    /// The box the glyphs cover from `origin`, as left, top, right, bottom.
    pub(super) fn at(self, origin: [f32; 2]) -> [f32; 4] {
        [
            origin[0] + self.min[0] as f32,
            origin[1] + self.min[1] as f32,
            origin[0] + self.max[0] as f32,
            origin[1] + self.max[1] as f32,
        ]
    }

    /// Whether every glyph of the run at `source_raster_rect` lies inside
    /// what `viewport` shows of `clip`, so none needs its own test.
    pub(crate) fn within_viewport(
        self,
        source_raster_rect: Rect,
        clip: Option<Rect>,
        viewport: ViewportUniformParams,
        root_scale: f32,
    ) -> bool {
        if self.min[0] > self.max[0] || !root_scale.is_finite() || root_scale <= 0.0 {
            return false;
        }
        let left = (source_raster_rect.x + self.min[0] as f32) / root_scale;
        let top = (source_raster_rect.y + self.min[1] as f32) / root_scale;
        let right = (source_raster_rect.x + self.max[0] as f32) / root_scale;
        let bottom = (source_raster_rect.y + self.max[1] as f32) / root_scale;
        let viewport_rect = viewport.scene_rect(root_scale);
        let visible = match clip {
            Some(clip) => clip.intersect(viewport_rect),
            None => Some(viewport_rect),
        };
        visible
            .is_some_and(|visible| visible.contains(left, top) && visible.contains(right, bottom))
    }
}

pub(super) enum TextGlyphRunLookup {
    Cached {
        glyphs: RunGlyphs,
        bounds: GlyphRunBounds,
        entries: Option<Rc<[GlyphAtlasEntry]>>,
    },
    Collected {
        admitted: bool,
        bounds: GlyphRunBounds,
    },
}

/// A text's glyph run and where it draws.
pub(super) struct TextGlyphRunDraw<'a> {
    pub(super) text_draw: &'a TextDraw,
    pub(super) logical_rect: Rect,
    pub(super) raster_rect: Rect,
    pub(super) run_key: TextGlyphRunCacheKey,
    pub(super) run: TextGlyphRunLookup,
}

/// A run whose glyphs the atlas takes: its key, and the typefaces that draw
/// the masks which have left the mask cache.
#[derive(Clone, Copy)]
pub(super) struct RunToPlace<'a> {
    pub(super) key: TextGlyphRunCacheKey,
    pub(super) typefaces: &'a [Typeface],
}

/// Logs why a text fell back from the glyph atlas, when
/// `CRANPOSE_TEXT_ATLAS_FALLBACK_DIAG` asks.
pub(super) fn log_text_atlas_fallback(text_draw: &TextDraw) {
    if !text_atlas_fallback_diag_enabled() {
        return;
    }
    let preview: String = text_draw.string().text().chars().take(96).collect();
    log::warn!(
        "[text-atlas-fallback] node={:?} spans={} links={} text_len={} preview={:?} span_style={:?} paragraph_style={:?}",
        text_draw.node_id,
        text_draw.string().span_styles().len(),
        text_draw.string().links().len(),
        text_draw.string().text().len(),
        preview,
        text_draw.text_style.span_style,
        text_draw.text_style.paragraph_style,
    );
}

impl GlyphRunQuads<'_> {
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    /// Each glyph as an instance at `origin`. Every glyph of a run draws: its
    /// collection leaves out the zero-sized and the transparent ones.
    pub(super) fn instances_at(
        &self,
        origin: [f32; 2],
    ) -> impl Iterator<Item = GlyphInstance> + '_ {
        let glyphs = self.glyphs;
        let texel = self.texel;
        self.entries
            .iter()
            .enumerate()
            .filter_map(move |(index, entry)| {
                let glyph = glyphs.box_at(index)?;
                let x0 = origin[0] + glyph.x as f32;
                let y0 = origin[1] + glyph.y as f32;
                let uv = glyph_atlas_uv_rect(*entry, texel);
                Some(GlyphInstance {
                    rect: [
                        x0,
                        y0,
                        x0 + f32::from(glyph.width),
                        y0 + f32::from(glyph.height),
                    ],
                    uv: [uv.min[0], uv.min[1], uv.max[0], uv.max[1]],
                    uv_bounds: uv.sample_bounds,
                    color: [
                        glyph.color.0.clamp(0.0, 1.0),
                        glyph.color.1.clamp(0.0, 1.0),
                        glyph.color.2.clamp(0.0, 1.0),
                        glyph.color.3.clamp(0.0, 1.0),
                    ],
                })
            })
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = CachedTextGlyphQuad> + '_ {
        let glyphs = self.glyphs;
        let texel = self.texel;
        self.entries
            .iter()
            .enumerate()
            .filter_map(move |(index, entry)| {
                let glyph = glyphs.box_at(index)?;
                Some(cached_text_glyph_quad(&glyph, *entry, texel))
            })
    }
}

pub(crate) struct CachedGpuTextGlyphRun {
    pub(super) span: GlyphRunSpan,
    pub(super) atlas_generation: u64,
    /// The frame the run last drew in; a run idle for
    /// [`TEXT_GLYPH_GPU_RUN_IDLE_FRAMES`] gives its quads back.
    pub(super) last_frame: Cell<u64>,
}

pub(super) fn cached_text_glyph_quad(
    glyph: &RunGlyphBox,
    entry: GlyphAtlasEntry,
    texel: f32,
) -> CachedTextGlyphQuad {
    CachedTextGlyphQuad {
        x: glyph.x,
        y: glyph.y,
        width: usize::from(glyph.width),
        height: usize::from(glyph.height),
        color: (
            glyph.color.0.clamp(0.0, 1.0),
            glyph.color.1.clamp(0.0, 1.0),
            glyph.color.2.clamp(0.0, 1.0),
            glyph.color.3.clamp(0.0, 1.0),
        ),
        uv: glyph_atlas_uv_rect(entry, texel),
    }
}

/// `quad` at `source_raster_rect`'s origin. `None` for a quad that draws
/// nothing.
pub(super) fn cached_text_glyph_instance(
    source_raster_rect: Rect,
    quad: &CachedTextGlyphQuad,
) -> Option<GlyphInstance> {
    if quad.width == 0 || quad.height == 0 || quad.color.3 <= 0.0 {
        return None;
    }
    let x0 = source_raster_rect.x + quad.x as f32;
    let y0 = source_raster_rect.y + quad.y as f32;
    Some(GlyphInstance {
        rect: [x0, y0, x0 + quad.width as f32, y0 + quad.height as f32],
        uv: [
            quad.uv.min[0],
            quad.uv.min[1],
            quad.uv.max[0],
            quad.uv.max[1],
        ],
        uv_bounds: quad.uv.sample_bounds,
        color: [quad.color.0, quad.color.1, quad.color.2, quad.color.3],
    })
}

fn cached_text_glyph_quad_logical_rect(
    source_raster_rect: Rect,
    quad: &CachedTextGlyphQuad,
    root_scale: f32,
) -> Option<Rect> {
    if !root_scale.is_finite() || root_scale <= 0.0 {
        return None;
    }
    Some(Rect {
        x: (source_raster_rect.x + quad.x as f32) / root_scale,
        y: (source_raster_rect.y + quad.y as f32) / root_scale,
        width: quad.width as f32 / root_scale,
        height: quad.height as f32 / root_scale,
    })
}

pub(super) fn cached_text_glyph_quad_is_visible_in_viewport(
    source_raster_rect: Rect,
    quad: &CachedTextGlyphQuad,
    clip: Option<Rect>,
    viewport: ViewportUniformParams,
    root_scale: f32,
) -> bool {
    cached_text_glyph_quad_logical_rect(source_raster_rect, quad, root_scale)
        .is_some_and(|rect| draw_rect_is_visible_in_viewport(rect, clip, viewport, root_scale))
}

pub(super) enum CachedEmit {
    Done,
    Fallback,
}

pub(super) struct GlyphEmitOut<'a> {
    pub(super) instances: &'a mut GlyphInstances,
    pub(super) cmds: &'a mut Vec<GlyphDrawCmd>,
    pub(super) hit_stats: Option<&'a FrameStats>,
}

pub(super) fn record_shared_glyph_cmd(
    atlas: &TextGlyphAtlas,
    (range, kind): (std::ops::Range<usize>, GlyphQuads),
    (extent, scissor, viewport): (GlyphExtent, TargetRect, ViewportUniformParams),
    glyph_cmds: &mut Vec<GlyphDrawCmd>,
) -> Option<ExactPlainDraw> {
    if range.is_empty() {
        return None;
    }
    let (clip, bounds) = if viewport.transform.is_identity() {
        shared_glyph_clip(extent, scissor, viewport)
    } else {
        (None, scissor)
    };
    glyph_cmds.push(GlyphDrawCmd::shared(
        (range, kind),
        clip,
        bounds,
        atlas.bind_group(viewport.transform),
    ));
    Some(ExactPlainDraw {
        alignment: match kind {
            GlyphQuads::Aligned => CachedPlainAlignment::Aligned,
            GlyphQuads::Plain | GlyphQuads::Turned => CachedPlainAlignment::Plain,
        },
        scissor: clip,
        bounds,
    })
}

// Emits a previously prepared exact hit (empty, plain/clipped plain, or
// transformed) straight into the frame's glyph buffers and command list.
#[inline]
pub(super) fn emit_exact_text_hit(
    exact: ExactHit<'_>,
    atlas: &TextGlyphAtlas,
    viewport: ViewportUniformParams,
    glyph_instances: &mut GlyphInstances,
    glyph_cmds: &mut Vec<GlyphDrawCmd>,
    stats: &FrameStats,
) {
    match exact {
        ExactHit::Empty => {}
        ExactHit::Plain { instances, draw } => {
            if !instances.is_empty() {
                let start = glyph_instances.plain.len();
                glyph_instances.plain.extend_from_slice(instances);
                let end = glyph_instances.plain.len();
                let kind = match draw.alignment {
                    CachedPlainAlignment::Aligned => GlyphQuads::Aligned,
                    CachedPlainAlignment::Plain => GlyphQuads::Plain,
                };
                glyph_cmds.push(GlyphDrawCmd::shared(
                    (start..end, kind),
                    draw.scissor,
                    draw.bounds,
                    atlas.bind_group(crate::geometry::SegmentTransform::IDENTITY),
                ));
                stats.record_text_glyph_atlas_hits(u32::try_from(end - start).unwrap_or(u32::MAX));
            }
        }
        ExactHit::Turned { instances, scissor } => {
            if !instances.is_empty() {
                let start = glyph_instances.turned.len();
                glyph_instances.turned.extend_from_slice(instances);
                let end = glyph_instances.turned.len();
                glyph_cmds.push(GlyphDrawCmd::shared(
                    (start..end, GlyphQuads::Turned),
                    None,
                    scissor,
                    atlas.bind_group(viewport.transform),
                ));
                stats.record_text_glyph_atlas_hits(u32::try_from(end - start).unwrap_or(u32::MAX));
            }
        }
    }
}

#[inline]
pub(super) fn text_draw_scissor(
    text_draw: &TextDraw,
    raster_rect: Rect,
    root_scale: f32,
    viewport: ViewportUniformParams,
) -> Option<TargetRect> {
    let reach = text_draw.glyph_reach(raster_rect, text_draw.scale() * root_scale);
    let draw_rect = Rect {
        x: reach.x / root_scale,
        y: reach.y / root_scale,
        width: reach.width / root_scale,
        height: reach.height / root_scale,
    };
    scissor_rect_for_layer(draw_rect, text_draw.clip(), root_scale, viewport)
}

// Emits a cached shared text run at its current placement, skipping run-key
// hashing, LRU lookups, atlas UV math and color clamping, and updates the
// entry's latest prepared instances and command so a subsequent equal frame
// takes the direct `Exact` path. Out of line: only a text that moved comes here.
#[inline(never)]
pub(super) fn emit_cached_text_run(
    (item_cache, slot): (&mut TextItemCache, u32),
    atlas: &TextGlyphAtlas,
    (text_draw, logical): (&TextDraw, (Rect, f32)),
    (viewport, root_scale): (ViewportUniformParams, f32),
    out: GlyphEmitOut<'_>,
) -> CachedEmit {
    let (_, raster_rect, _, _, _) = text_raster_geometry_at(text_draw, logical, root_scale);
    let origin = [raster_rect.x, raster_rect.y];
    if origin[0].abs() >= MAX_EXACT_ORIGIN || origin[1].abs() >= MAX_EXACT_ORIGIN {
        return CachedEmit::Fallback;
    }
    let Some(scissor) = text_draw_scissor(text_draw, raster_rect, root_scale, viewport) else {
        item_cache.remember_exact_empty(slot, (text_draw, logical.0, viewport));
        return CachedEmit::Done;
    };
    let (base_origin, raw_bounds, run_len) = item_cache.run_meta(slot);
    if run_len == 0 {
        item_cache.remember_exact_empty(slot, (text_draw, logical.0, viewport));
        return CachedEmit::Done;
    }
    let run_bounds = GlyphRunBounds {
        min: [raw_bounds[0], raw_bounds[1]],
        max: [raw_bounds[2], raw_bounds[3]],
    };
    let cut = glyph_cut_edges(text_draw.clip(), scissor, viewport, root_scale);
    let bounds = run_bounds.at(origin);
    let delta = [origin[0] - base_origin[0], origin[1] - base_origin[1]];
    if (delta[0] != 0.0 || delta[1] != 0.0) && text_draw.has_gradient() {
        return CachedEmit::Fallback;
    }
    let turned = !viewport.transform.is_identity();
    if !turned
        && cut.is_none_or(|edges| {
            bounds[0] >= edges[0]
                && bounds[1] >= edges[1]
                && bounds[2] <= edges[2]
                && bounds[3] <= edges[3]
        })
        && run_bounds.within_viewport(raster_rect, text_draw.clip(), viewport, root_scale)
    {
        emit_cached_whole_plain(
            (item_cache, slot),
            (text_draw, logical.0, origin, bounds),
            (scissor, viewport),
            atlas,
            (&mut out.instances.plain, out.cmds, out.hit_stats),
        );
        return CachedEmit::Done;
    }
    emit_clipped_or_turned_from_slot(
        (item_cache, slot, delta),
        (text_draw, logical.0, raster_rect, run_bounds, scissor, cut),
        (viewport, root_scale, atlas),
        out,
    );
    CachedEmit::Done
}

// Emits clipped plain or transformed glyphs from the unclipped run stored in
// `item_cache` at `slot`, records the draw command, and stores the prepared
// slice back into `item_cache` as the entry's latest exact draw.
pub(super) fn emit_clipped_or_turned_from_slot(
    (item_cache, slot, delta): (&mut TextItemCache, u32, [f32; 2]),
    (text_draw, logical, raster_rect, run_bounds, scissor, cut): (
        &TextDraw,
        Rect,
        Rect,
        GlyphRunBounds,
        TargetRect,
        Option<[f32; 4]>,
    ),
    (viewport, root_scale, atlas): (ViewportUniformParams, f32, &TextGlyphAtlas),
    out: GlyphEmitOut<'_>,
) {
    let GlyphEmitOut {
        instances: glyph_instances,
        cmds: glyph_cmds,
        hit_stats,
    } = out;
    let turned = !viewport.transform.is_identity();
    let instance_start = glyph_instances.len_for(viewport.transform);
    let mut extent = GlyphExtent::EMPTY;
    let kind = if !turned {
        emit_cached_clipped_plain(
            item_cache.run_instances(slot),
            delta,
            (run_bounds, raster_rect, text_draw.clip(), cut),
            (viewport, root_scale),
            &mut glyph_instances.plain,
            &mut extent,
        )
    } else {
        emit_cached_turned(
            item_cache.run_instances(slot),
            delta,
            (run_bounds, raster_rect, text_draw.clip(), cut),
            (viewport, root_scale),
            &mut glyph_instances.turned,
        );
        GlyphQuads::Turned
    };
    let instance_end = glyph_instances.len_for(viewport.transform);
    let appended = instance_end - instance_start;
    if let Some(stats) = hit_stats {
        stats.record_text_glyph_atlas_hits(u32::try_from(appended).unwrap_or(u32::MAX));
    }
    if appended == 0 {
        item_cache.remember_exact_empty(slot, (text_draw, logical, viewport));
        return;
    }
    if turned {
        glyph_cmds.push(GlyphDrawCmd::shared(
            (instance_start..instance_end, kind),
            None,
            scissor,
            atlas.bind_group(viewport.transform),
        ));
        item_cache.remember_exact_turned(
            slot,
            (text_draw, logical, viewport),
            scissor,
            &glyph_instances.turned[instance_start..instance_end],
        );
        return;
    }
    let (clip, cmd_bounds) = shared_glyph_clip(extent, scissor, viewport);
    glyph_cmds.push(GlyphDrawCmd::shared(
        (instance_start..instance_end, kind),
        clip,
        cmd_bounds,
        atlas.bind_group(viewport.transform),
    ));
    let exact = ExactPlainDraw {
        alignment: match kind {
            GlyphQuads::Aligned => CachedPlainAlignment::Aligned,
            GlyphQuads::Plain | GlyphQuads::Turned => CachedPlainAlignment::Plain,
        },
        scissor: clip,
        bounds: cmd_bounds,
    };
    item_cache.remember_exact_plain(
        slot,
        (text_draw, logical, viewport),
        exact,
        &glyph_instances.plain[instance_start..instance_end],
    );
}

#[inline]
fn emit_cached_whole_plain(
    (item_cache, slot): (&mut TextItemCache, u32),
    (text_draw, logical, origin, bounds): (&TextDraw, Rect, [f32; 2], [f32; 4]),
    (scissor, viewport): (TargetRect, ViewportUniformParams),
    atlas: &TextGlyphAtlas,
    (plain, glyph_cmds, hit_stats): (
        &mut Vec<GlyphInstance>,
        &mut Vec<GlyphDrawCmd>,
        Option<&FrameStats>,
    ),
) {
    let mut extent = GlyphExtent::EMPTY;
    extent.add(bounds);
    let kind = GlyphQuads::plain_at(
        [origin[0], origin[1], origin[0], origin[1]],
        viewport.offset,
    );
    let (clip, cmd_bounds) = shared_glyph_clip(extent, scissor, viewport);
    let exact = ExactPlainDraw {
        alignment: match kind {
            GlyphQuads::Aligned => CachedPlainAlignment::Aligned,
            GlyphQuads::Plain | GlyphQuads::Turned => CachedPlainAlignment::Plain,
        },
        scissor: clip,
        bounds: cmd_bounds,
    };
    let instance_start = plain.len();
    item_cache.shift_whole_plain_in_place(
        slot,
        origin,
        (text_draw, logical, viewport),
        exact,
        plain,
    );
    let instance_end = plain.len();
    glyph_cmds.push(GlyphDrawCmd::shared(
        (instance_start..instance_end, kind),
        clip,
        cmd_bounds,
        atlas.bind_group(viewport.transform),
    ));
    if let Some(stats) = hit_stats {
        stats.record_text_glyph_atlas_hits(
            u32::try_from(instance_end - instance_start).unwrap_or(u32::MAX),
        );
    }
}

fn visible_logical_rect(
    clip: Option<Rect>,
    viewport: ViewportUniformParams,
    root_scale: f32,
) -> Option<Rect> {
    if !root_scale.is_finite() || root_scale <= 0.0 {
        return None;
    }
    let viewport_rect = viewport.scene_rect(root_scale);
    match clip {
        Some(clip) => clip.intersect(viewport_rect),
        None => Some(viewport_rect),
    }
}

#[inline]
fn for_each_cached_visible_glyph(
    instances: &[GlyphInstance],
    [dx, dy]: [f32; 2],
    (run_bounds, raster_rect, clip, cut): (GlyphRunBounds, Rect, Option<Rect>, Option<[f32; 4]>),
    (viewport, root_scale): (ViewportUniformParams, f32),
    mut sink: impl FnMut(GlyphInstance),
) {
    let whole_visible = run_bounds.within_viewport(raster_rect, clip, viewport, root_scale);
    let visible = (!whole_visible).then(|| visible_logical_rect(clip, viewport, root_scale));
    for glyph in instances {
        let rect = [
            glyph.rect[0] + dx,
            glyph.rect[1] + dy,
            glyph.rect[2] + dx,
            glyph.rect[3] + dy,
        ];
        if let Some(visible) = visible {
            let Some(visible) = visible else {
                break;
            };
            let logical = Rect {
                x: rect[0] / root_scale,
                y: rect[1] / root_scale,
                width: (rect[2] - rect[0]) / root_scale,
                height: (rect[3] - rect[1]) / root_scale,
            };
            if logical.intersect(visible).is_none() {
                continue;
            }
        }
        let shifted = GlyphInstance { rect, ..*glyph };
        let shifted = match cut {
            Some(edges) => shifted.clipped_to(edges),
            None => Some(shifted),
        };
        if let Some(shifted) = shifted {
            sink(shifted);
        }
    }
}

fn emit_cached_clipped_plain(
    instances: &[GlyphInstance],
    delta: [f32; 2],
    clip_state: (GlyphRunBounds, Rect, Option<Rect>, Option<[f32; 4]>),
    space: (ViewportUniformParams, f32),
    plain: &mut Vec<GlyphInstance>,
    extent: &mut GlyphExtent,
) -> GlyphQuads {
    let mut aligned = true;
    for_each_cached_visible_glyph(instances, delta, clip_state, space, |shifted| {
        aligned &= glyph_rect_aligned(shifted.rect, space.0.offset);
        extent.add(shifted.rect);
        plain.push(shifted);
    });
    if aligned {
        GlyphQuads::Aligned
    } else {
        GlyphQuads::Plain
    }
}

fn emit_cached_turned(
    instances: &[GlyphInstance],
    delta: [f32; 2],
    clip_state: (GlyphRunBounds, Rect, Option<Rect>, Option<[f32; 4]>),
    space: (ViewportUniformParams, f32),
    turned: &mut Vec<TurnedGlyph>,
) {
    let turn = space.0.transform;
    for_each_cached_visible_glyph(instances, delta, clip_state, space, |shifted| {
        turned.push(TurnedGlyph::new(shifted, turn));
    });
}

pub(super) fn collected_fits_u16(glyphs: &[AtlasGlyph]) -> bool {
    glyphs
        .iter()
        .all(|glyph| u16::try_from(glyph.width).is_ok() && u16::try_from(glyph.height).is_ok())
}

// The part of `text_draw`'s raster rect to rasterize: its glyphs' reach. Of a
// static text larger than `viewport` it is the part that `clip` shows, its
// glyphs outside skipped. A smaller one takes one image for as long as it
// scrolls over the edge of the clip.
pub(super) fn text_image_raster_rect(
    text_draw: &TextDraw,
    raster_rect: Rect,
    clip: Option<Rect>,
    viewport: ViewportUniformParams,
    root_scale: f32,
) -> Rect {
    let raster_rect = text_draw.glyph_reach(raster_rect, text_draw.scale() * root_scale);
    let (width, height) = (viewport.width as f32, viewport.height as f32);
    let longest = width.max(height);
    let fits = raster_rect.width.max(raster_rect.height) <= longest
        && raster_rect.width * raster_rect.height <= width * height;
    match clip {
        Some(clip) if text_draw.static_motion() && !fits => {
            let device_clip = Rect {
                x: (clip.x * root_scale).floor(),
                y: (clip.y * root_scale).floor(),
                width: ((clip.x + clip.width) * root_scale).ceil() - (clip.x * root_scale).floor(),
                height: ((clip.y + clip.height) * root_scale).ceil()
                    - (clip.y * root_scale).floor(),
            };
            raster_rect.intersect(device_clip).unwrap_or(raster_rect)
        }
        _ => raster_rect,
    }
}

pub(super) fn text_glyph_run_cache_key(
    text_draw: &TextDraw,
    raster_rect: Rect,
    text_scale: f32,
) -> TextGlyphRunCacheKey {
    let mut state = default_hash::new();
    super::hash_text_draw_for_cache(text_draw, raster_rect, text_scale, &mut state);
    (raster_rect.width <= 0.0 || raster_rect.height <= 0.0).hash(&mut state);
    TextGlyphRunCacheKey(state.finish())
}

pub(super) fn evict_idle_runs<K: Clone + Eq + Hash, V>(
    cache: &mut BoundedLruCache<K, V>,
    frame: u64,
    (idle_frames, last_frame): (u64, impl Fn(&V) -> u64),
    mut evicted: impl FnMut(V),
) {
    while cache
        .peek_lru()
        .is_some_and(|(_, value)| frame.saturating_sub(last_frame(value)) > idle_frames)
    {
        if let Some((_, value)) = cache.pop_lru() {
            evicted(value);
        }
    }
}

pub(super) fn keep_run_slices(
    run: CachedTextGlyphRun,
    scratch: &mut RunGlyphScratch,
    entries: &mut RcSlicePool<GlyphAtlasEntry>,
) {
    run.glyphs.give_back(scratch);
    if let Some(atlas_entries) = run.atlas_entries {
        entries.give(atlas_entries);
    }
}

// Appends the glyphs of the run at `raster_rect` that `space` shows, cut to
// `cut`, under its turn when it has one. Out of line: most texts show whole.
#[inline(never)]
pub(super) fn append_visible_glyphs(
    (raster_rect, quads): (Rect, GlyphRunQuads<'_>),
    (clip, cut): (Option<Rect>, Option<[f32; 4]>),
    DrawSpace { viewport, scale }: DrawSpace,
    instances: &mut GlyphInstances,
) -> (GlyphQuads, GlyphExtent) {
    let mut extent = GlyphExtent::EMPTY;
    let turn = viewport.transform;
    if !turn.is_identity() {
        let turned = &mut instances.turned;
        for_each_visible_glyph(raster_rect, quads, (clip, cut), viewport, scale, |glyph| {
            turned.push(TurnedGlyph::new(glyph, turn));
        });
        return (GlyphQuads::Turned, extent);
    }
    let plain = &mut instances.plain;
    let mut aligned = true;
    for_each_visible_glyph(raster_rect, quads, (clip, cut), viewport, scale, |glyph| {
        aligned &= glyph_rect_aligned(glyph.rect, viewport.offset);
        extent.add(glyph.rect);
        plain.push(glyph);
    });
    let kind = if aligned {
        GlyphQuads::Aligned
    } else {
        GlyphQuads::Plain
    };
    (kind, extent)
}

#[cfg(test)]
#[path = "tests/glyph_run_bounds_tests.rs"]
mod tests;
