#[cfg(not(target_arch = "wasm32"))]
use std::rc::Rc;
use std::{
    cell::Cell,
    hash::{Hash, Hasher},
};

use cranpose_core::{collections::bounded_lru::BoundedLruCache, hash::default as default_hash};
use cranpose_ui_graphics::Rect;

#[cfg(not(target_arch = "wasm32"))]
use super::glyph_draws::unclipped_glyph_bounds;
use super::{
    GlyphDrawCmd, GlyphExtent, GlyphInstance, GlyphInstances, GlyphQuads, TargetRect, TurnedGlyph,
    ViewportUniformParams,
    glyph_atlas::TextGlyphAtlas,
    glyph_cut_edges, glyph_rect_aligned, scissor_rect_for_layer, shared_glyph_clip,
    text_item_cache::{
        CachedPlainAlignment, ExactHit, ExactPlainDraw, MAX_EXACT_ORIGIN, TextItemCache,
    },
    text_raster_geometry_at,
};
use crate::{
    geometry::SegmentTransform, glyph_run_arena::GlyphRunSpan, gpu_stats::FrameStats,
    scene::TextDraw,
};

pub(super) const MAX_TEXT_GLYPH_MASK_CACHE_ITEMS: usize = 8192;

// The coverage bytes they hold: every pixel of a 4K screen. All 8192 masks of
// 16 dp text take 5.7 MB at a density of 3 and 0.7 MB at 1; of a title at
// 171 pixels they would take 68 MB.
pub(super) const MAX_TEXT_GLYPH_MASK_CACHE_BYTES: usize = 8 * 1024 * 1024;

// The long runs drawn before of which the renderer knows: twice as many as
// it retains.
pub(super) const DRAWN_GLYPH_RUNS_SLOTS: usize = 2 * MAX_TEXT_GLYPH_GPU_RUN_CACHE_ITEMS;

pub(super) const OUTGROWN_GLYPH_RUNS_SLOTS: usize = 16;

pub(super) const MAX_TEXT_GLYPH_GPU_RUN_CACHE_ITEMS: usize = 1024;

// Frames a text's quads or image may go undrawn before they are freed.
// Shorter than the shape store's span: a list scrolling at speed leaves
// several screens of text behind each second, which at 120 frames held 12
// to 19 MB of GPU quads on a scrolling feed.
pub(super) const TEXT_GLYPH_RUN_IDLE_FRAMES: u64 = 30;

// Frames a retained run's quads stay on the GPU undrawn. On the desktop
// gauntlet at tier 16, 270 retained runs drew each frame while 30 frames
// held 650 of them; 8 frames hold 400 and write 25 runs a frame again
// instead of 16.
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

// The pixels a run's glyphs cover with coverage, from its raster origin:
// the box every consumer of the run's place tests, as the rows and columns
// of a glyph's mask that hold none draw nothing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct GlyphRunBounds {
    pub(super) min: [i32; 2],
    pub(super) max: [i32; 2],
}

impl GlyphRunBounds {
    // The bounds of a run that covers no pixel.
    pub(super) const EMPTY: Self = Self {
        min: [i32::MAX; 2],
        max: [i32::MIN; 2],
    };

    // Grows the box by a mask at `at` whose ink has `ink` as its left, top,
    // right and bottom edges.
    #[inline]
    pub(super) fn add(&mut self, at: [i32; 2], ink: [u16; 4]) {
        let [left, top, right, bottom] = ink.map(i32::from);
        if left >= right || top >= bottom {
            return;
        }
        self.min = [self.min[0].min(at[0] + left), self.min[1].min(at[1] + top)];
        self.max = [
            self.max[0].max(at[0] + right),
            self.max[1].max(at[1] + bottom),
        ];
    }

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

pub(crate) struct CachedGpuTextGlyphRun {
    pub(super) span: GlyphRunSpan,
    pub(super) atlas_generation: u64,
    /// The frame the run last drew in; a run idle for
    /// [`TEXT_GLYPH_GPU_RUN_IDLE_FRAMES`] gives its quads back.
    pub(super) last_frame: Cell<u64>,
}

pub(super) enum CachedEmit {
    Done,
    Fallback,
}

pub(super) struct GlyphEmitOut<'a, 'b> {
    pub(super) instances: &'a mut GlyphInstances,
    pub(super) cmds: &'a mut GlyphCmdSink<'b>,
    pub(super) hit_stats: Option<&'a FrameStats>,
}

// Where shared glyph draw commands append, letting a caller coalesce directly
// into held front commands from `merge_from` on.
pub(crate) struct GlyphCmdSink<'a> {
    pub(crate) cmds: &'a mut Vec<GlyphDrawCmd>,
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) merge_from: usize,
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) merged_bounds: Option<TargetRect>,
}

impl<'a> GlyphCmdSink<'a> {
    #[inline]
    pub(crate) fn new(cmds: &'a mut Vec<GlyphDrawCmd>) -> Self {
        #[cfg(not(target_arch = "wasm32"))]
        let merge_from = cmds.len();
        Self {
            cmds,
            #[cfg(not(target_arch = "wasm32"))]
            merge_from,
            #[cfg(not(target_arch = "wasm32"))]
            merged_bounds: None,
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[inline]
    pub(crate) fn with_merge_from(cmds: &'a mut Vec<GlyphDrawCmd>, merge_from: usize) -> Self {
        Self {
            cmds,
            merge_from,
            merged_bounds: None,
        }
    }
}

pub(super) fn within_edges(covered: [f32; 4], edges: Option<[f32; 4]>) -> bool {
    edges.is_none_or(|edges| {
        covered[0] >= edges[0]
            && covered[1] >= edges[1]
            && covered[2] <= edges[2]
            && covered[3] <= edges[3]
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn rect_inset_contains(outer: [f32; 4], inner: [f32; 4]) -> bool {
    inner[0] >= outer[0] + 1.0
        && inner[1] >= outer[1] + 1.0
        && inner[2] <= outer[2] - 1.0
        && inner[3] <= outer[3] - 1.0
}

#[cfg(not(target_arch = "wasm32"))]
fn reach_within_viewport_and_clip(
    reach: Rect,
    clip: Option<Rect>,
    viewport: ViewportUniformParams,
    root_scale: f32,
) -> bool {
    let [ox, oy] = viewport.offset;
    let valid = viewport.transform.is_identity()
        && (1e-4..=1e4).contains(&root_scale)
        && reach.width > 0.0
        && reach.height > 0.0
        && ox.abs() < 65_536.0
        && oy.abs() < 65_536.0
        && viewport.width <= 65_536
        && viewport.height <= 65_536;
    if !valid {
        return false;
    }
    let inner = [
        reach.x,
        reach.y,
        reach.x + reach.width,
        reach.y + reach.height,
    ];
    let vp = [
        ox,
        oy,
        ox + viewport.width as f32,
        oy + viewport.height as f32,
    ];
    if !rect_inset_contains(vp, inner) {
        return false;
    }
    clip.is_none_or(|clip| {
        clip.width > 0.0
            && clip.height > 0.0
            && rect_inset_contains(
                [
                    clip.x * root_scale,
                    clip.y * root_scale,
                    (clip.x + clip.width) * root_scale,
                    (clip.y + clip.height) * root_scale,
                ],
                inner,
            )
    })
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Copy)]
pub(super) enum PreparedScissor {
    Unclipped,
    Clipped(TargetRect),
}

#[cfg(target_arch = "wasm32")]
#[derive(Clone, Copy)]
pub(super) struct PreparedScissor(pub(super) TargetRect);

impl PreparedScissor {
    #[cfg_attr(target_arch = "wasm32", inline)]
    pub(super) fn of(
        text_draw: &TextDraw,
        reach: Rect,
        viewport: ViewportUniformParams,
        root_scale: f32,
    ) -> Option<Self> {
        #[cfg(not(target_arch = "wasm32"))]
        if reach_within_viewport_and_clip(reach, text_draw.clip(), viewport, root_scale) {
            return Some(Self::Unclipped);
        }
        let scissor = text_draw_scissor(text_draw, reach, root_scale, viewport)?;
        #[cfg(not(target_arch = "wasm32"))]
        return Some(Self::Clipped(scissor));
        #[cfg(target_arch = "wasm32")]
        Some(Self(scissor))
    }

    #[cfg_attr(target_arch = "wasm32", inline)]
    pub(super) fn resolve(
        self,
        text_draw: &TextDraw,
        reach: Rect,
        viewport: ViewportUniformParams,
        root_scale: f32,
    ) -> Option<TargetRect> {
        #[cfg(not(target_arch = "wasm32"))]
        match self {
            Self::Clipped(scissor) => Some(scissor),
            Self::Unclipped => text_draw_scissor(text_draw, reach, root_scale, viewport),
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = (text_draw, reach, viewport, root_scale);
            Some(self.0)
        }
    }

    #[cfg_attr(target_arch = "wasm32", inline)]
    pub(super) fn cut_edges_and_whole(
        self,
        clip: Option<Rect>,
        reach: Rect,
        viewport: ViewportUniformParams,
        root_scale: f32,
    ) -> (Option<[f32; 4]>, bool) {
        #[cfg(not(target_arch = "wasm32"))]
        let scissor = match self {
            Self::Unclipped => return (None, true),
            Self::Clipped(scissor) => scissor,
        };
        #[cfg(target_arch = "wasm32")]
        let scissor = self.0;
        let edges = glyph_cut_edges(clip, scissor, viewport, root_scale);
        let covered = [
            reach.x,
            reach.y,
            reach.x + reach.width,
            reach.y + reach.height,
        ];
        (
            edges,
            viewport.transform.is_identity() && within_edges(covered, edges),
        )
    }
}

pub(super) enum SharedGlyphScissor {
    #[cfg(not(target_arch = "wasm32"))]
    Unclipped([f32; 4]),
    Clipped(GlyphExtent, TargetRect),
}

#[cfg_attr(target_arch = "wasm32", inline(never))]
fn push_shared_glyph_cmd(
    atlas: &TextGlyphAtlas,
    (range, kind): (std::ops::Range<usize>, GlyphQuads),
    (scissor, bounds): (Option<TargetRect>, TargetRect),
    transform: &SegmentTransform,
    out: &mut GlyphCmdSink<'_>,
) {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let atlas_ref = atlas.bind_group_ref(*transform);
        if out.cmds.len() > out.merge_from
            && let Some(last) = out.cmds.last_mut()
            && last.try_merge_shared_range((range.clone(), kind), scissor, bounds, atlas_ref)
        {
            out.merged_bounds = Some(bounds);
            return;
        }
        out.cmds.push(GlyphDrawCmd::shared(
            (range, kind),
            scissor,
            bounds,
            Rc::clone(atlas_ref),
        ));
    }
    #[cfg(target_arch = "wasm32")]
    out.cmds.push(GlyphDrawCmd::shared(
        (range, kind),
        scissor,
        bounds,
        atlas.bind_group(*transform),
    ));
}

pub(super) fn record_shared_glyph_cmd(
    atlas: &TextGlyphAtlas,
    (range, kind): (std::ops::Range<usize>, GlyphQuads),
    (scissor, viewport): (SharedGlyphScissor, ViewportUniformParams),
    glyph_cmds: &mut GlyphCmdSink<'_>,
) -> Option<ExactPlainDraw> {
    if range.is_empty() {
        return None;
    }
    let (clip, bounds) = match scissor {
        #[cfg(not(target_arch = "wasm32"))]
        SharedGlyphScissor::Unclipped(covered) => {
            (None, unclipped_glyph_bounds(covered, viewport.offset))
        }
        SharedGlyphScissor::Clipped(extent, scissor) => {
            if viewport.transform.is_identity() {
                shared_glyph_clip(extent, scissor, viewport)
            } else {
                (None, scissor)
            }
        }
    };
    push_shared_glyph_cmd(
        atlas,
        (range, kind),
        (clip, bounds),
        &viewport.transform,
        glyph_cmds,
    );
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
    glyph_cmds: &mut GlyphCmdSink<'_>,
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
                push_shared_glyph_cmd(
                    atlas,
                    (start..end, kind),
                    (draw.scissor, draw.bounds),
                    &SegmentTransform::IDENTITY,
                    glyph_cmds,
                );
                stats.record_text_glyph_atlas_hits(u32::try_from(end - start).unwrap_or(u32::MAX));
            }
        }
        ExactHit::Turned { instances, scissor } => {
            if !instances.is_empty() {
                let start = glyph_instances.turned.len();
                glyph_instances.turned.extend_from_slice(instances);
                let end = glyph_instances.turned.len();
                push_shared_glyph_cmd(
                    atlas,
                    (start..end, GlyphQuads::Turned),
                    (None, scissor),
                    &viewport.transform,
                    glyph_cmds,
                );
                stats.record_text_glyph_atlas_hits(u32::try_from(end - start).unwrap_or(u32::MAX));
            }
        }
    }
}

// Which pixels of the target show what `text_draw` draws within `reach`, the
// part of its raster box that its glyphs cover.
#[inline]
pub(super) fn text_draw_scissor(
    text_draw: &TextDraw,
    reach: Rect,
    root_scale: f32,
    viewport: ViewportUniformParams,
) -> Option<TargetRect> {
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
    out: GlyphEmitOut<'_, '_>,
) -> CachedEmit {
    let (_, raster_rect, _, _, _) = text_raster_geometry_at(text_draw, logical, root_scale);
    let origin = [raster_rect.x, raster_rect.y];
    if origin[0].abs() >= MAX_EXACT_ORIGIN || origin[1].abs() >= MAX_EXACT_ORIGIN {
        return CachedEmit::Fallback;
    }
    let reach = text_draw.glyph_reach(raster_rect, text_draw.scale() * root_scale);
    let Some(scissor) = text_draw_scissor(text_draw, reach, root_scale, viewport) else {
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
        (
            text_draw,
            logical.0,
            RunCut {
                clip: text_draw.clip(),
                raster_rect,
                bounds: run_bounds,
                scissor,
                edges: cut,
            },
        ),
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
    (text_draw, logical, cut): (&TextDraw, Rect, RunCut),
    (viewport, root_scale, atlas): (ViewportUniformParams, f32, &TextGlyphAtlas),
    mut out: GlyphEmitOut<'_, '_>,
) {
    let drawn = emit_cut_run(
        (item_cache.run_instances(slot), delta),
        cut,
        (viewport, root_scale, atlas),
        &mut out,
    );
    let instances = out.instances;
    let place = (text_draw, logical, viewport);
    match drawn {
        CutDraw::Nothing => item_cache.remember_exact_empty(slot, place),
        CutDraw::Plain(quads, exact) => {
            item_cache.remember_exact_plain(slot, place, exact, &instances.plain[quads]);
        }
        CutDraw::Turned(quads) => {
            let quads = &instances.turned[quads];
            item_cache.remember_exact_turned(slot, place, cut.scissor, quads);
        }
    }
}

// Where a run is drawn that its clip or the edge of the target cuts, or a
// turn of its layer.
#[derive(Clone, Copy)]
pub(super) struct RunCut {
    pub(super) clip: Option<Rect>,
    pub(super) raster_rect: Rect,
    pub(super) bounds: GlyphRunBounds,
    pub(super) scissor: TargetRect,
    // Where its quads are cut: see [`glyph_cut_edges`].
    pub(super) edges: Option<[f32; 4]>,
}

// The quads that [`emit_cut_run`] added.
pub(super) enum CutDraw {
    Nothing,
    Plain(std::ops::Range<usize>, ExactPlainDraw),
    Turned(std::ops::Range<usize>),
}

// Emits the parts of `quads`, moved by `delta`, that `cut` leaves, with their
// draw command.
pub(super) fn emit_cut_run(
    (quads, delta): (&[GlyphInstance], [f32; 2]),
    cut: RunCut,
    (viewport, root_scale, atlas): (ViewportUniformParams, f32, &TextGlyphAtlas),
    out: &mut GlyphEmitOut<'_, '_>,
) -> CutDraw {
    let turned = !viewport.transform.is_identity();
    let start = out.instances.len_for(viewport.transform);
    let mut extent = GlyphExtent::EMPTY;
    let clip_state = (cut.bounds, cut.raster_rect, cut.clip, cut.edges);
    let space = (viewport, root_scale);
    let kind = if turned {
        let turned = &mut out.instances.turned;
        emit_cached_turned(quads, delta, clip_state, space, turned);
        GlyphQuads::Turned
    } else {
        let plain = &mut out.instances.plain;
        emit_cached_clipped_plain(quads, delta, clip_state, space, plain, &mut extent)
    };
    let range = start..out.instances.len_for(viewport.transform);
    if let Some(stats) = out.hit_stats {
        stats.record_text_glyph_atlas_hits(u32::try_from(range.len()).unwrap_or(u32::MAX));
    }
    let drawn = (range.clone(), kind);
    let scissor = SharedGlyphScissor::Clipped(extent, cut.scissor);
    match record_shared_glyph_cmd(atlas, drawn, (scissor, viewport), out.cmds) {
        None => CutDraw::Nothing,
        Some(_) if turned => CutDraw::Turned(range),
        Some(exact) => CutDraw::Plain(range, exact),
    }
}

#[inline]
fn emit_cached_whole_plain(
    (item_cache, slot): (&mut TextItemCache, u32),
    (text_draw, logical, origin, bounds): (&TextDraw, Rect, [f32; 2], [f32; 4]),
    (scissor, viewport): (TargetRect, ViewportUniformParams),
    atlas: &TextGlyphAtlas,
    (plain, glyph_cmds, hit_stats): (
        &mut Vec<GlyphInstance>,
        &mut GlyphCmdSink<'_>,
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
    push_shared_glyph_cmd(
        atlas,
        (instance_start..instance_end, kind),
        (clip, cmd_bounds),
        &viewport.transform,
        glyph_cmds,
    );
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
) {
    while cache
        .peek_lru()
        .is_some_and(|(_, value)| frame.saturating_sub(last_frame(value)) > idle_frames)
    {
        cache.pop_lru();
    }
}

#[cfg(test)]
#[path = "tests/glyph_run_bounds_tests.rs"]
mod tests;
