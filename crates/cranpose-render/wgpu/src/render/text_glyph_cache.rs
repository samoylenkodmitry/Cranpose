use std::{
    cell::Cell,
    hash::{Hash, Hasher},
    rc::Rc,
};

use cranpose_core::{collections::bounded_lru::BoundedLruCache, hash::default as default_hash};
use cranpose_ui_graphics::{Rect, float::is_finite_positive, whole};

#[cfg(not(any(target_arch = "wasm32", target_os = "zkvm")))]
pub(super) use super::glyph_cut::cut_run_in_place;
pub(super) use super::glyph_cut::{CutDraw, RunCut, emit_cut_run, within_edges};
use super::{
    GlyphDrawCmd, GlyphExtent, GlyphInstances, GlyphQuads, TargetRect, ViewportUniformParams,
    glyph_atlas::TextGlyphAtlas,
    glyph_cut_edges,
    glyph_draws::unclipped_glyph_bounds,
    scissor_rect_for_layer, shared_glyph_clip,
    text_item_cache::{
        CachedPlainAlignment, ExactHit, ExactPlainDraw, MAX_EXACT_ORIGIN, PlainCutKind,
        TextItemCache, extend_moved_glyphs,
    },
};
use crate::{
    geometry::{SegmentTransform, canonicalize_device_coordinate},
    glyph_run_arena::GlyphRunSpan,
    gpu_stats::FrameStats,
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

    // Grows the box by a non-empty ink box `[min_x, min_y]`..`[max_x, max_y]`.
    #[inline]
    pub(super) fn add_box(&mut self, min: [i32; 2], max: [i32; 2]) {
        self.min = [self.min[0].min(min[0]), self.min[1].min(min[1])];
        self.max = [self.max[0].max(max[0]), self.max[1].max(max[1])];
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
        if self.min[0] > self.max[0] || !is_finite_positive(root_scale) {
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

// Where shared glyph draw commands append, letting a caller coalesce directly
// into held front plain commands from `merge_from` on. Bounds of a merged draw
// are written as two `u64` words so reading them back in `PassPrep::text_item`
// never hits an x86 store-to-load forwarding stall across 32-bit stores.
pub(crate) struct GlyphCmdSink<'a> {
    pub(crate) cmds: &'a mut Vec<GlyphDrawCmd>,
    pub(crate) merge_from: usize,
    merged: bool,
    merged_xy: u64,
    merged_wh: u64,
}

impl<'a> GlyphCmdSink<'a> {
    #[inline]
    pub(crate) fn new(cmds: &'a mut Vec<GlyphDrawCmd>) -> Self {
        let merge_from = cmds.len();
        Self {
            cmds,
            merge_from,
            merged: false,
            merged_xy: 0,
            merged_wh: 0,
        }
    }

    #[inline]
    pub(crate) fn with_merge_from(cmds: &'a mut Vec<GlyphDrawCmd>, merge_from: usize) -> Self {
        Self {
            cmds,
            merge_from,
            merged: false,
            merged_xy: 0,
            merged_wh: 0,
        }
    }

    #[inline]
    fn record_merged(&mut self, (x, y, w, h): TargetRect) {
        self.merged = true;
        self.merged_xy = u64::from(x) | (u64::from(y) << 32);
        self.merged_wh = u64::from(w) | (u64::from(h) << 32);
    }

    #[inline]
    pub(crate) fn merged_packed(&self) -> Option<(u64, u64)> {
        self.merged.then_some((self.merged_xy, self.merged_wh))
    }

    #[cfg(test)]
    pub(crate) fn merged_bounds(&self) -> Option<TargetRect> {
        self.merged.then(|| {
            let xy = self.merged_xy.to_le_bytes();
            let wh = self.merged_wh.to_le_bytes();
            (
                u32::from_le_bytes([xy[0], xy[1], xy[2], xy[3]]),
                u32::from_le_bytes([xy[4], xy[5], xy[6], xy[7]]),
                u32::from_le_bytes([wh[0], wh[1], wh[2], wh[3]]),
                u32::from_le_bytes([wh[4], wh[5], wh[6], wh[7]]),
            )
        })
    }
}

pub(super) struct GlyphEmitOut<'a, 'b> {
    pub(super) instances: &'a mut GlyphInstances,
    pub(super) cmds: &'a mut GlyphCmdSink<'b>,
    pub(super) hit_stats: Option<&'a FrameStats>,
}

fn rect_inset_contains(outer: [f32; 4], inner: [f32; 4]) -> bool {
    inner[0] >= outer[0] + 1.0
        && inner[1] >= outer[1] + 1.0
        && inner[2] <= outer[2] - 1.0
        && inner[3] <= outer[3] - 1.0
}

#[cfg_attr(
    not(target_arch = "wasm32"),
    expect(
        clippy::inline_always,
        reason = "shared by text_resources and glyph_snapshot; out of line counters-present rose +28k Ir/frame"
    )
)]
#[cfg_attr(not(target_arch = "wasm32"), inline(always))]
#[cfg_attr(target_arch = "wasm32", inline)]
pub(super) fn reach_within_viewport_and_clip(
    text_draw: &TextDraw,
    reach: Rect,
    viewport: &ViewportUniformParams,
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
    let Some(clip) = text_draw.clip() else {
        return true;
    };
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
}

#[derive(Clone, Copy)]
pub(super) enum PreparedScissor {
    Unclipped,
    Clipped(TargetRect),
}

impl PreparedScissor {
    pub(super) fn of(
        text_draw: &TextDraw,
        reach: Rect,
        viewport: &ViewportUniformParams,
        root_scale: f32,
    ) -> Option<Self> {
        if reach_within_viewport_and_clip(text_draw, reach, viewport, root_scale) {
            return Some(Self::Unclipped);
        }
        text_draw_scissor(text_draw, reach, root_scale, viewport).map(Self::Clipped)
    }

    pub(super) fn resolve(
        self,
        text_draw: &TextDraw,
        reach: Rect,
        viewport: &ViewportUniformParams,
        root_scale: f32,
    ) -> Option<TargetRect> {
        match self {
            Self::Clipped(scissor) => Some(scissor),
            Self::Unclipped => text_draw_scissor(text_draw, reach, root_scale, viewport),
        }
    }

    pub(super) fn cut_edges_and_whole(
        self,
        clip: Option<Rect>,
        reach: Rect,
        viewport: &ViewportUniformParams,
        root_scale: f32,
    ) -> (Option<[f32; 4]>, bool) {
        let Self::Clipped(scissor) = self else {
            return (None, true);
        };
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
    Unclipped([f32; 4]),
    Clipped(GlyphExtent, TargetRect),
}

#[cfg_attr(
    not(target_arch = "wasm32"),
    expect(
        clippy::inline_always,
        reason = "hot unclipped aligned merge called on every moving/exact text hit"
    )
)]
#[cfg_attr(not(target_arch = "wasm32"), inline(always))]
fn push_aligned_unclipped_glyph_cmd(
    atlas: &TextGlyphAtlas,
    (start, count): (usize, usize),
    bounds: TargetRect,
    out: &mut GlyphCmdSink<'_>,
) {
    let atlas_ref = atlas.bind_group_ref(SegmentTransform::Identity);
    if out.cmds.len() > out.merge_from
        && let Some(last) = out.cmds.last_mut()
        && last.try_merge_shared_range(
            (start..start + count, GlyphQuads::Aligned),
            None,
            bounds,
            atlas_ref,
        )
    {
        out.record_merged(bounds);
        return;
    }
    push_new_shared_glyph_cmd(
        out.cmds,
        (start..start + count, GlyphQuads::Aligned),
        (None, bounds),
        atlas_ref,
    );
}

#[cfg_attr(not(target_arch = "wasm32"), inline)]
pub(super) fn push_shared_glyph_cmd(
    atlas: &TextGlyphAtlas,
    (range, kind): (std::ops::Range<usize>, GlyphQuads),
    (scissor, bounds): (Option<TargetRect>, TargetRect),
    transform: &SegmentTransform,
    out: &mut GlyphCmdSink<'_>,
) {
    let atlas_ref = atlas.bind_group_ref(*transform);
    // Keep turned commands separate so `group_glyph_kinds` sees per-cell
    // bounds when upright and turned cells interleave in one held run.
    if kind != GlyphQuads::Turned
        && out.cmds.len() > out.merge_from
        && let Some(last) = out.cmds.last_mut()
        && last.try_merge_shared_range((range.clone(), kind), scissor, bounds, atlas_ref)
    {
        out.record_merged(bounds);
        return;
    }
    push_new_shared_glyph_cmd(out.cmds, (range, kind), (scissor, bounds), atlas_ref);
}

#[inline(never)]
fn push_new_shared_glyph_cmd(
    cmds: &mut Vec<GlyphDrawCmd>,
    (range, kind): (std::ops::Range<usize>, GlyphQuads),
    (scissor, bounds): (Option<TargetRect>, TargetRect),
    atlas_ref: &Rc<crate::owned::Owned<wgpu::BindGroup>>,
) {
    cmds.push(GlyphDrawCmd::shared(
        (range, kind),
        scissor,
        bounds,
        Rc::clone(atlas_ref),
    ));
}

pub(super) fn record_shared_glyph_cmd(
    atlas: &TextGlyphAtlas,
    (range, kind): (std::ops::Range<usize>, GlyphQuads),
    (scissor, viewport): (SharedGlyphScissor, &ViewportUniformParams),
    glyph_cmds: &mut GlyphCmdSink<'_>,
) -> Option<ExactPlainDraw> {
    if range.is_empty() {
        return None;
    }
    let (clip, bounds) = match scissor {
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
        alignment: CachedPlainAlignment::of(kind),
        scissor: clip,
        bounds,
    })
}

// Emits a previously prepared exact hit (empty, plain/clipped plain, or
// transformed) straight into the frame's glyph buffers and command list.
#[cfg_attr(not(target_arch = "wasm32"), inline)]
pub(super) fn emit_exact_text_hit(
    exact: ExactHit<'_>,
    atlas: &TextGlyphAtlas,
    viewport: &ViewportUniformParams,
    glyph_instances: &mut GlyphInstances,
    glyph_cmds: &mut GlyphCmdSink<'_>,
    stats: &FrameStats,
) {
    match exact {
        ExactHit::Empty => {}
        ExactHit::Plain {
            instances,
            moved,
            draw,
        } => {
            if !instances.is_empty() {
                let start = glyph_instances.plain.len();
                // A node that draws again in this frame with other content overwrites
                // its run in the cache, so the list holds copies.
                extend_moved_glyphs(&mut glyph_instances.plain, instances, moved);
                let end = glyph_instances.plain.len();
                if draw.scissor.is_none() && draw.alignment == CachedPlainAlignment::Aligned {
                    push_aligned_unclipped_glyph_cmd(
                        atlas,
                        (start, end - start),
                        draw.bounds,
                        glyph_cmds,
                    );
                } else {
                    push_shared_glyph_cmd(
                        atlas,
                        (start..end, draw.alignment.quads()),
                        (draw.scissor, draw.bounds),
                        &SegmentTransform::Identity,
                        glyph_cmds,
                    );
                }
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
    viewport: &ViewportUniformParams,
) -> Option<TargetRect> {
    let draw_rect = Rect {
        x: reach.x / root_scale,
        y: reach.y / root_scale,
        width: reach.width / root_scale,
        height: reach.height / root_scale,
    };
    scissor_rect_for_layer(draw_rect, text_draw.clip(), root_scale, *viewport)
}

// Rounds one non-negative device coordinate matching `whole::round` (and
// `whole::round(canonicalize_device_coordinate(v))` when snapped to 1/16 px):
// for `0 <= v < 2^18`, `v * 16` is exact below `2^22`, so rounding `v * 16`
// to `q` and computing `(q + 8) >> 4` is bit-exact without float-to-int
// saturation guards or a second rounding pass.
#[cfg_attr(not(target_arch = "wasm32"), inline)]
fn try_round_origin_axis(value: f32, snapped: bool) -> Option<i32> {
    if snapped {
        const MAX_SNAPPED_BITS: u32 = 262_144.0_f32.to_bits();
        if value.to_bits() < MAX_SNAPPED_BITS {
            return whole::try_round_to_i32_fast(
                value * crate::geometry::DEVICE_SNAP_SUBPIXEL_STEPS,
            )
            .map(|q| (q + 8) >> 4);
        }
        None
    } else {
        whole::try_round_to_i32_fast(value)
    }
}

#[cold]
#[inline(never)]
fn text_raster_origin_slow(text_draw: &TextDraw, logical: Rect, root_scale: f32) -> [f32; 2] {
    let mut x = logical.x * root_scale;
    let mut y = logical.y * root_scale;
    if text_draw.has_snap_anchor() {
        x = canonicalize_device_coordinate(x);
        y = canonicalize_device_coordinate(y);
    }
    [whole::round(x), whole::round(y)]
}

#[cfg_attr(not(target_arch = "wasm32"), inline)]
fn text_raster_origin_fast(
    text_draw: &TextDraw,
    logical: Rect,
    root_scale: f32,
) -> ([f32; 2], Option<[i32; 2]>) {
    let snapped = text_draw.has_snap_anchor();
    if let (Some(ox), Some(oy)) = (
        try_round_origin_axis(logical.x * root_scale, snapped),
        try_round_origin_axis(logical.y * root_scale, snapped),
    ) {
        return ([ox as f32, oy as f32], Some([ox, oy]));
    }
    (
        text_raster_origin_slow(text_draw, logical, root_scale),
        None,
    )
}

#[cfg_attr(not(target_arch = "wasm32"), inline)]
fn finish_aligned_plain_cmd(
    atlas: &TextGlyphAtlas,
    start: usize,
    count: usize,
    bounds: TargetRect,
    out: &mut GlyphEmitOut<'_, '_>,
) {
    if count > 0 {
        push_aligned_unclipped_glyph_cmd(atlas, (start, count), bounds, out.cmds);
        if let Some(stats) = &mut out.hit_stats {
            stats.record_text_glyph_atlas_hits(u32::try_from(count).unwrap_or(u32::MAX));
        }
    }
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
    (viewport, root_scale): (&ViewportUniformParams, f32),
    mut out: GlyphEmitOut<'_, '_>,
) -> CachedEmit {
    let (origin, origin_i32) = text_raster_origin_fast(text_draw, logical.0, root_scale);
    if origin_i32.is_none()
        && (origin[0].abs() >= MAX_EXACT_ORIGIN || origin[1].abs() >= MAX_EXACT_ORIGIN)
    {
        return CachedEmit::Fallback;
    }
    let start = out.instances.plain.len();
    if let Some((bounds, count)) = item_cache.try_emit_fast_plain(
        slot,
        (text_draw, logical.0, origin, origin_i32),
        (viewport, root_scale),
        &mut out.instances.plain,
    ) {
        finish_aligned_plain_cmd(atlas, start, count, bounds, &mut out);
        return CachedEmit::Done;
    }
    emit_cached_text_run_slow(
        (item_cache, slot),
        atlas,
        (text_draw, logical.0, origin),
        (viewport, root_scale),
        out,
    )
}

#[cold]
#[inline(never)]
fn emit_cached_text_run_slow(
    (item_cache, slot): (&mut TextItemCache, u32),
    atlas: &TextGlyphAtlas,
    (text_draw, logical, origin): (&TextDraw, Rect, [f32; 2]),
    (viewport, root_scale): (&ViewportUniformParams, f32),
    mut out: GlyphEmitOut<'_, '_>,
) -> CachedEmit {
    let raster_rect = Rect {
        x: origin[0],
        y: origin[1],
        width: whole::ceil(logical.width * root_scale).max(1.0),
        height: whole::ceil(logical.height * root_scale).max(1.0),
    };
    let reach = text_draw.glyph_reach(raster_rect, text_draw.scale() * root_scale);
    let Some(scissor) = text_draw_scissor(text_draw, reach, root_scale, viewport) else {
        item_cache.remember_exact_empty(slot, (text_draw, logical, viewport));
        return CachedEmit::Done;
    };
    let (base_origin, raw_bounds, run_len) = item_cache.run_meta(slot);
    if run_len == 0 {
        item_cache.remember_exact_empty(slot, (text_draw, logical, viewport));
        return CachedEmit::Done;
    }
    let run_bounds = GlyphRunBounds {
        min: [raw_bounds[0], raw_bounds[1]],
        max: [raw_bounds[2], raw_bounds[3]],
    };
    let cut = glyph_cut_edges(text_draw.clip(), scissor, viewport, root_scale);
    let bounds = run_bounds.at(origin);
    let delta = [origin[0] - base_origin[0], origin[1] - base_origin[1]];
    let turned = !viewport.transform.is_identity();
    if !turned
        && cut.is_none_or(|edges| {
            bounds[0] >= edges[0]
                && bounds[1] >= edges[1]
                && bounds[2] <= edges[2]
                && bounds[3] <= edges[3]
        })
        && run_bounds.within_viewport(raster_rect, text_draw.clip(), *viewport, root_scale)
    {
        let mut extent = GlyphExtent::EMPTY;
        extent.add(bounds);
        let kind = GlyphQuads::plain_at(
            [origin[0], origin[1], origin[0], origin[1]],
            viewport.offset,
        );
        let (clip, cmd_bounds) = shared_glyph_clip(extent, scissor, viewport);
        let exact = ExactPlainDraw {
            alignment: CachedPlainAlignment::of(kind),
            scissor: clip,
            bounds: cmd_bounds,
        };
        emit_cached_whole_plain(
            (item_cache, slot),
            (text_draw, logical, origin),
            (exact, viewport),
            atlas,
            &mut out,
        );
        return CachedEmit::Done;
    }
    emit_clipped_or_turned_from_slot(
        (item_cache, slot, delta),
        (
            text_draw,
            logical,
            reach,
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

fn reach_cut_kind(
    origin: [f32; 2],
    reach: Rect,
    exact: ExactPlainDraw,
    (visible, root_scale): (Rect, f32),
    viewport: &ViewportUniformParams,
) -> PlainCutKind {
    if !viewport.transform.is_identity()
        || exact.scissor.is_some()
        || exact.alignment != CachedPlainAlignment::Aligned
    {
        return PlainCutKind::Clipped;
    }
    let rel_ox = origin[0] - viewport.offset[0];
    let rel_oy = origin[1] - viewport.offset[1];
    if rel_ox.abs() >= MAX_EXACT_ORIGIN
        || rel_oy.abs() >= MAX_EXACT_ORIGIN
        || !whole::is_whole(rel_ox)
        || !whole::is_whole(rel_oy)
    {
        return PlainCutKind::Clipped;
    }
    let visible_edges = [
        visible.x * root_scale,
        visible.y * root_scale,
        (visible.x + visible.width) * root_scale,
        (visible.y + visible.height) * root_scale,
    ];
    let reach_edges = [
        reach.x,
        reach.y,
        reach.x + reach.width,
        reach.y + reach.height,
    ];
    if !within_edges(reach_edges, Some(visible_edges)) {
        return PlainCutKind::Clipped;
    }
    #[expect(
        clippy::cast_possible_truncation,
        reason = "rel_ox and rel_oy are whole values below MAX_EXACT_ORIGIN"
    )]
    let (ox_i, oy_i) = (rel_ox as i32, rel_oy as i32);
    let (bx, by, bw, bh) = exact.bounds;
    if viewport.width > 65_536 || viewport.height > 65_536 {
        return PlainCutKind::Clipped;
    }
    #[expect(
        clippy::cast_possible_wrap,
        reason = "exact.bounds lies within viewport <= 65_536"
    )]
    let edges = [
        bx as i32 - ox_i,
        by as i32 - oy_i,
        (bx + bw) as i32 - ox_i,
        (by + bh) as i32 - oy_i,
    ];
    let (Ok(x0), Ok(y0), Ok(x1), Ok(y1)) = (
        i16::try_from(edges[0]),
        i16::try_from(edges[1]),
        i16::try_from(edges[2]),
        i16::try_from(edges[3]),
    ) else {
        return PlainCutKind::Clipped;
    };
    PlainCutKind::ReachCut {
        origin,
        rel_bounds: [x0, y0, x1, y1],
    }
}

// Emits clipped plain or transformed glyphs from the unclipped run stored in
// `item_cache` at `slot`, records the draw command, and stores the prepared
// slice back into `item_cache` as the entry's latest exact draw.
pub(super) fn emit_clipped_or_turned_from_slot(
    (item_cache, slot, delta): (&mut TextItemCache, u32, [f32; 2]),
    (text_draw, logical, reach, cut): (&TextDraw, Rect, Rect, RunCut),
    (viewport, root_scale, atlas): (&ViewportUniformParams, f32, &TextGlyphAtlas),
    mut out: GlyphEmitOut<'_, '_>,
) {
    let origin = [cut.raster_rect.x, cut.raster_rect.y];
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
        CutDraw::Plain(quads, exact, visible) => {
            let kind = reach_cut_kind(origin, reach, exact, (visible, root_scale), viewport);
            item_cache.remember_exact_plain(slot, place, exact, kind, &instances.plain[quads]);
        }
        CutDraw::Turned(quads) => {
            let quads = &instances.turned[quads];
            item_cache.remember_exact_turned(slot, place, cut.scissor, quads);
        }
    }
}

#[inline]
fn emit_cached_whole_plain(
    (item_cache, slot): (&mut TextItemCache, u32),
    (text_draw, logical, origin): (&TextDraw, Rect, [f32; 2]),
    (exact, viewport): (ExactPlainDraw, &ViewportUniformParams),
    atlas: &TextGlyphAtlas,
    out: &mut GlyphEmitOut<'_, '_>,
) {
    let plain = &mut out.instances.plain;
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
        (instance_start..instance_end, exact.alignment.quads()),
        (exact.scissor, exact.bounds),
        &viewport.transform,
        out.cmds,
    );
    if let Some(stats) = &mut out.hit_stats {
        stats.record_text_glyph_atlas_hits(
            u32::try_from(instance_end - instance_start).unwrap_or(u32::MAX),
        );
    }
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
