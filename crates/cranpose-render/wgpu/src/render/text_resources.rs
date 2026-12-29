use std::{
    cell::Cell,
    hash::{Hash, Hasher},
    rc::Rc,
};

use cranpose_core::{
    collections::{bounded_lru::BoundedLruCache, recent_hashes::RecentHashes},
    hash::default as default_hash,
};
use cranpose_render_common::{
    glyph_mask::GlyphMaskCache, text_atlas::draw_solid_text, text_canvas::TextPixels,
    text_raster::rasterize_text,
};
use cranpose_ui_graphics::{FxHasher, ImageBitmap, ImageSampling, Point, Rect};

use super::{
    DrawSpace, FrameUploads, GlyphDrawCmd, GlyphExtent, GlyphInstance, GlyphInstances, GlyphQuads,
    GlyphRunBounds, GlyphSamplers, ImageBatch, ImageTextures, MAX_TEXT_GLYPH_GPU_RUN_CACHE_ITEMS,
    PassDepth, RETAINED_TEXT_GLYPH_RUN_MIN_QUADS, TEXT_GLYPH_GPU_RUN_IDLE_FRAMES,
    ViewportUniformParams, draw_rect_is_visible_in_viewport,
    glyph_atlas::TextGlyphAtlas,
    glyph_cut_edges,
    glyph_instance::AtlasTexels,
    glyph_writer::GlyphWriter,
    log_text_atlas_fallback,
    paragraph_glyph_cache::{ParagraphDrawInput, ParagraphGlyphCache, emit_changing_paragraph},
    sampling_under,
    text_glyph_cache::{
        CachedEmit, CachedGpuTextGlyphRun, DRAWN_GLYPH_RUNS_SLOTS, GlyphCmdSink, GlyphEmitOut,
        MAX_TEXT_GLYPH_MASK_CACHE_BYTES, MAX_TEXT_GLYPH_MASK_CACHE_ITEMS,
        OUTGROWN_GLYPH_RUNS_SLOTS, PreparedScissor, RunCut, SharedGlyphScissor,
        TextGlyphRunCacheKey, emit_cached_text_run, emit_clipped_or_turned_from_slot, emit_cut_run,
        emit_exact_text_hit, evict_idle_runs, record_shared_glyph_cmd, text_draw_scissor,
        text_glyph_run_cache_key, text_image_raster_rect, within_edges,
    },
    text_image_cache::{TextImageCache, TextImageCacheKey},
    text_item_cache::{
        MAX_EXACT_ORIGIN, MAX_INDEXED_NODE_ID, RunQuads, StoreTextItem, TextItemCache, TextItemHit,
    },
    text_raster_geometry_at, text_raster_geometry_for_draw,
};
use crate::{
    frame_graph::UploadMode, glyph_run_arena::GlyphRunArena, gpu_stats::FrameStats, scene::TextDraw,
};

// A run drawn from the shared quads, and where.
struct SharedRun<'a> {
    text_draw: &'a TextDraw,
    logical: Rect,
    raster_rect: Rect,
    reach: Rect,
    bounds: GlyphRunBounds,
    scissor: super::TargetRect,
    // The edges that cut it: see [`glyph_cut_edges`].
    edges: Option<[f32; 4]>,
    quads: WrittenQuads,
}

// The list at whose end a run's quads were written, and the first of them.
#[derive(Clone, Copy)]
enum WrittenQuads {
    // The frame's, from which they are drawn.
    Frame(usize),
    // The node cache's, which keeps them there when it takes the text.
    Cache(usize),
}

// `PreparedScissor::Unclipped` guarantees identity transform and at least 1 px
// margin from `reach` to both the viewport and any clip. Rounding `reach`
// conservatively to whole target pixels (staying strictly inside
// `canonicalize_device_coordinate`'s 1/32 snap) keeps texts whose `glyph_part`
// height is fractional on the unclipped fast path.
#[inline(always)]
pub(super) fn unclipped_interior_fits(
    reach: Rect,
    covered: [f32; 4],
    bounds: GlyphRunBounds,
    written: usize,
    [ox, oy]: [f32; 2],
) -> bool {
    const CANONICAL_MARGIN: f32 = 1.0 / 16.0;
    written == 0
        || (bounds.min[0] < bounds.max[0]
            && bounds.min[1] < bounds.max[1]
            && covered[0] - ox
                >= cranpose_ui_graphics::whole::floor(reach.x + CANONICAL_MARGIN - ox)
            && covered[1] - oy
                >= cranpose_ui_graphics::whole::floor(reach.y + CANONICAL_MARGIN - oy)
            && covered[2] - ox
                <= cranpose_ui_graphics::whole::ceil(reach.x + reach.width - CANONICAL_MARGIN - ox)
            && covered[3] - oy
                <= cranpose_ui_graphics::whole::ceil(
                    reach.y + reach.height - CANONICAL_MARGIN - oy,
                ))
}

#[inline]
fn store_text_item(
    text_draw: &TextDraw,
    logical: Rect,
    (viewport, root_scale): (ViewportUniformParams, f32),
    origin: [f32; 2],
    bounds: GlyphRunBounds,
) -> StoreTextItem<'_> {
    StoreTextItem {
        text_draw,
        logical,
        viewport,
        root_scale,
        base_origin: origin,
        run_bounds: [bounds.min[0], bounds.min[1], bounds.max[0], bounds.max[1]],
    }
}

pub(crate) struct TextResources {
    pub(super) image_cache: TextImageCache,
    pub(super) glyph_atlas: TextGlyphAtlas,
    // The long runs drawn in the frames before: a run that comes back is
    // retained, as one that changes each frame gains nothing from it.
    pub(super) drawn_glyph_runs: RecentHashes<4>,
    // The runs that filled an empty atlas of the largest size. A full atlas
    // is not reset for them again.
    outgrown_glyph_runs: RecentHashes<4>,
    pub(super) glyph_gpu_run_cache:
        BoundedLruCache<TextGlyphRunCacheKey, Rc<CachedGpuTextGlyphRun>>,
    pub(super) glyph_run_arena: GlyphRunArena,
    pub(super) glyph_run_frame: u64,
    pub(super) glyph_mask_cache: GlyphMaskCache,
    item_cache: TextItemCache,
    pub(super) paragraph_cache: ParagraphGlyphCache,
    pub(crate) in_retained_span: bool,
}

// A retained run's quads are uploaded whole: under a turn only the shared
// path cuts them to a clip.
fn clip_needs_cut(text_draw: &TextDraw, viewport: ViewportUniformParams) -> bool {
    !viewport.transform.is_identity() && text_draw.clip().is_some()
}

impl TextResources {
    pub(super) fn new(
        glyph_atlas: TextGlyphAtlas,
        copy_free: UploadMode,
        font_hinting: cranpose_text::FontHinting,
    ) -> Self {
        Self {
            image_cache: TextImageCache::new(),
            glyph_atlas,
            drawn_glyph_runs: RecentHashes::new(DRAWN_GLYPH_RUNS_SLOTS),
            outgrown_glyph_runs: RecentHashes::new(OUTGROWN_GLYPH_RUNS_SLOTS),
            glyph_gpu_run_cache: BoundedLruCache::with_capacity_at_least_one(
                MAX_TEXT_GLYPH_GPU_RUN_CACHE_ITEMS,
            ),
            glyph_run_arena: GlyphRunArena::new(copy_free),
            glyph_run_frame: 0,
            glyph_mask_cache: GlyphMaskCache::with_capacity_at_least_one(
                MAX_TEXT_GLYPH_MASK_CACHE_ITEMS,
            )
            .with_most_bytes(MAX_TEXT_GLYPH_MASK_CACHE_BYTES)
            .with_static_hinting(font_hinting),
            item_cache: TextItemCache::default(),
            paragraph_cache: ParagraphGlyphCache::new(),
            in_retained_span: false,
        }
    }

    pub(super) fn record_cache_sizes(&self, stats: &FrameStats) {
        stats.text_pool_size.set(self.image_cache.len() as u32);
        stats
            .text_item_paint_slots
            .set(self.item_cache.paint_slots());
    }

    pub(crate) fn glyph_atlas_generation(&self) -> u64 {
        self.glyph_atlas.generation()
    }

    #[cfg(not(any(target_arch = "wasm32", target_os = "zkvm")))]
    pub(crate) fn glyph_table_snapshot(&self) -> super::glyph_snapshot::GlyphTableSnapshot<'_> {
        super::glyph_snapshot::GlyphTableSnapshot {
            table: self.glyph_atlas.table(),
            atlas_texels: AtlasTexels::of_atlas(self.glyph_atlas.size()),
            hinting: self.glyph_mask_cache.static_hinting(),
        }
    }

    #[cfg(not(any(target_arch = "wasm32", target_os = "zkvm")))]
    pub(crate) fn touch_glyph_table_slots(
        &mut self,
        used: &[u64; super::glyph_table::GLYPH_TABLE_SLOTS_WORDS],
    ) {
        self.glyph_atlas.touch_used_table_slots(used);
    }

    #[cfg(not(any(target_arch = "wasm32", target_os = "zkvm")))]
    pub(crate) fn allows_parallel_plain_ops(&self) -> bool {
        self.item_cache.stores_suppressed() || self.item_cache.is_empty()
    }

    #[cfg(not(any(target_arch = "wasm32", target_os = "zkvm")))]
    pub(crate) fn glyph_atlas_bind_group_ref(
        &self,
        transform: crate::geometry::SegmentTransform,
    ) -> &Rc<crate::owned::Owned<wgpu::BindGroup>> {
        self.glyph_atlas.bind_group_ref(transform)
    }

    pub(crate) fn begin_frame(&mut self, packet: &crate::frame_packet::FramePacket) {
        if self.glyph_atlas.prepare_for_frame(packet) {
            self.begin_text_glyph_run_frame();
        }
        self.item_cache
            .set_frame_text_count(packet.scenes.total_texts());
    }

    pub(super) fn begin_text_glyph_run_frame(&mut self) {
        self.glyph_run_frame += 1;
        let frame = self.glyph_run_frame;
        self.glyph_atlas.begin_frame();
        self.image_cache.begin_frame();
        self.item_cache.begin_frame(self.glyph_atlas.generation());
        evict_idle_runs(
            &mut self.glyph_gpu_run_cache,
            frame,
            (TEXT_GLYPH_GPU_RUN_IDLE_FRAMES, |run| run.last_frame.get()),
        );
        self.glyph_run_arena.begin_frame();
        let evacuating = self.glyph_run_arena.evacuating();
        self.paragraph_cache
            .begin_frame(frame, self.glyph_atlas.generation(), evacuating);
        if !evacuating.is_empty() {
            let moving: Vec<TextGlyphRunCacheKey> = self
                .glyph_gpu_run_cache
                .iter()
                .filter(|(_, run)| evacuating.contains(&run.span.chunk()))
                .map(|(key, _)| *key)
                .collect();
            for key in &moving {
                self.glyph_gpu_run_cache.pop(key);
            }
        }
    }

    /// What every pixel of a frame depends on besides its items: the clear
    /// colour, the glyph atlas and the debug switches.
    pub(super) fn frame_setting(&self, clear: wgpu::Color, debug_toggles: u64) -> u64 {
        let mut state = FxHasher::default();
        for channel in [clear.r, clear.g, clear.b, clear.a] {
            state.write_u64(channel.to_bits());
        }
        state.write_u64(self.glyph_atlas.generation());
        state.write_u64(debug_toggles);
        state.finish()
    }

    fn rasterize_text_draw_to_image(
        &mut self,
        text_draw: &TextDraw,
        raster_rect: Rect,
        source_origin: Point,
        text_scale: f32,
    ) -> Option<ImageBitmap> {
        rasterize_text(
            text_draw
                .raster_request(raster_rect, text_scale)
                .with_origin(source_origin),
            Some(&mut self.glyph_mask_cache),
        )
        .and_then(TextPixels::into_image)
    }

    pub(super) fn retained_text_glyph_run(
        &mut self,
        cache_key: TextGlyphRunCacheKey,
    ) -> Option<Rc<CachedGpuTextGlyphRun>> {
        let atlas_generation = self.glyph_atlas.generation();
        let frame = self.glyph_run_frame;
        self.glyph_gpu_run_cache
            .get(&cache_key)
            .filter(|cached| cached.atlas_generation == atlas_generation)
            .inspect(|cached| cached.last_frame.set(frame))
            .cloned()
    }

    /// Writes the glyphs the pass placed in the atlas to its texture, ahead
    /// of the submit that draws them.
    pub(crate) fn flush_glyph_uploads(&mut self, upload: &mut FrameUploads<'_>) {
        self.glyph_atlas.flush_uploads(upload.queue, upload.stats);
    }

    // Adds each glyph of `text_draw` that covers a pixel to `quads`, for a text
    // whose top left corner sits at `origin` in their space, and returns what
    // they cover from that corner. `None`, adding none, for a text that cannot
    // draw from the atlas or whose glyphs it cannot hold.
    fn write_glyphs(
        &mut self,
        (text_draw, raster_rect, text_scale): (&TextDraw, Rect, f32),
        origin: [f32; 2],
        quads: &mut Vec<GlyphInstance>,
        upload: &mut FrameUploads<'_>,
    ) -> Option<GlyphRunBounds> {
        let start = quads.len();
        let hinting = self.glyph_mask_cache.static_hinting();
        let mut emptied_largest = false;
        for _ in 0..2 {
            let atlas_texels = AtlasTexels::of_atlas(self.glyph_atlas.size());
            let mut writer = GlyphWriter {
                atlas_texels,
                atlas: &mut self.glyph_atlas,
                masks: &mut self.glyph_mask_cache,
                stats: upload.stats,
                quads,
                origin,
                bounds: GlyphRunBounds::EMPTY,
                full: false,
            };
            let request = text_draw.raster_request(raster_rect, text_scale);
            if !draw_solid_text(request, hinting, &mut writer) {
                quads.truncate(start);
                log_text_atlas_fallback(text_draw);
                return None;
            }
            let (bounds, full) = (writer.bounds, writer.full);
            if !full {
                upload.stats.record_text_glyph_run_collected();
                let written = quads.len() - start;
                let written = u32::try_from(written).unwrap_or(u32::MAX);
                upload.stats.record_text_glyph_atlas_hits(written);
                return Some(bounds);
            }
            quads.truncate(start);
            let run = text_glyph_run_cache_key(text_draw, raster_rect, text_scale);
            if !self.empty_full_atlas(run, &mut emptied_largest, upload) {
                return None;
            }
        }
        None
    }

    // Writes the glyphs of `text` as [`Self::write_glyphs`] does, behind the
    // quads of the node cache.
    fn write_cached_glyphs(
        &mut self,
        text: (&TextDraw, Rect, f32),
        origin: [f32; 2],
        upload: &mut FrameUploads<'_>,
    ) -> Option<GlyphRunBounds> {
        // An atlas that empties on the way empties the cache too. The quads
        // before the text's stay then, drawn by no entry, until the cache
        // closes its gaps.
        let mut quads = std::mem::take(self.item_cache.quads());
        let bounds = self.write_glyphs(text, origin, &mut quads, upload);
        *self.item_cache.quads() = quads;
        bounds
    }

    // Empties the atlas, which had no room for `run`; returns false, leaving
    // it as it is, for a run that filled an empty atlas of the largest size.
    #[cold]
    #[inline(never)]
    pub(super) fn empty_full_atlas(
        &mut self,
        run: TextGlyphRunCacheKey,
        emptied_largest: &mut bool,
        upload: &mut FrameUploads<'_>,
    ) -> bool {
        if self.outgrown_glyph_runs.contains(run.0) {
            return false;
        }
        // The draws queued so far bind the full atlas: the glyphs they placed
        // reach it before a new atlas takes its place.
        let prev_size = self.glyph_atlas.size();
        self.flush_glyph_uploads(upload);
        self.glyph_atlas.reset(
            &upload.pipelines.device,
            &upload.pipelines.image_bind_group_layout,
            GlyphSamplers {
                nearest: &upload.pipelines.image_nearest_sampler,
                linear: &upload.pipelines.image_linear_sampler,
            },
        );
        let (generation, next_size) = (self.glyph_atlas.generation(), self.glyph_atlas.size());
        log::warn!("[text-glyph-atlas] reset gen={generation} {prev_size}->{next_size}");
        self.item_cache.sync_atlas(generation);
        self.paragraph_cache.clear();
        if *emptied_largest {
            self.outgrown_glyph_runs.put(run.0);
        }
        *emptied_largest = self.glyph_atlas.is_largest();
        true
    }

    pub(super) fn retained_glyph_viewport(
        viewport: ViewportUniformParams,
        source_raster_rect: Rect,
    ) -> ViewportUniformParams {
        if !viewport.transform.is_identity() {
            return ViewportUniformParams {
                origin: [source_raster_rect.x, source_raster_rect.y],
                ..viewport
            };
        }
        ViewportUniformParams {
            offset: [
                viewport.offset[0] - source_raster_rect.x,
                viewport.offset[1] - source_raster_rect.y,
            ],
            ..viewport
        }
    }

    // The retained quads of the run `key` of `text_draw`, written now when it
    // was drawn before and holds enough of them. `None` for a run that draws
    // from the shared quads.
    fn retain_text_glyph_run(
        &mut self,
        key: TextGlyphRunCacheKey,
        text: (&TextDraw, Rect, f32),
        upload: &mut FrameUploads<'_>,
    ) -> Option<Rc<CachedGpuTextGlyphRun>> {
        if let Some(run) = self.retained_text_glyph_run(key) {
            return Some(run);
        }
        if !self.drawn_glyph_runs.contains(key.0) {
            return None;
        }
        self.write_retained_text_glyph_run(key, text, upload)
    }

    #[cold]
    #[inline(never)]
    fn write_retained_text_glyph_run(
        &mut self,
        key: TextGlyphRunCacheKey,
        text: (&TextDraw, Rect, f32),
        upload: &mut FrameUploads<'_>,
    ) -> Option<Rc<CachedGpuTextGlyphRun>> {
        let mut staged = std::mem::take(self.glyph_run_arena.staged());
        let start = staged.len();
        let written = self.write_glyphs(text, [0.0, 0.0], &mut staged, upload);
        let retained =
            written.is_some() && staged.len() - start >= RETAINED_TEXT_GLYPH_RUN_MIN_QUADS;
        if !retained {
            staged.truncate(start);
        }
        *self.glyph_run_arena.staged() = staged;
        retained
            .then(|| self.retain_staged(key, start, &upload.pipelines.device))
            .flatten()
    }

    // Places the quads staged from `start` on in a retained GPU buffer; `None`
    // when the buffers cannot hold them.
    #[cfg_attr(target_arch = "wasm32", inline(never))]
    pub(super) fn place_retained_run(
        arena: &mut GlyphRunArena,
        device: &wgpu::Device,
        start: usize,
        atlas_generation: u64,
        frame: u64,
    ) -> Option<Rc<CachedGpuTextGlyphRun>> {
        let span = arena.place_staged(device, start)?;
        Some(Rc::new(CachedGpuTextGlyphRun {
            span,
            atlas_generation,
            last_frame: Cell::new(frame),
        }))
    }

    // Keeps the quads staged from `start` on, which start at the raster origin
    // of the run `key`, in a GPU buffer; `None` when the buffers cannot hold
    // them.
    pub(super) fn retain_staged(
        &mut self,
        key: TextGlyphRunCacheKey,
        start: usize,
        device: &wgpu::Device,
    ) -> Option<Rc<CachedGpuTextGlyphRun>> {
        let run = Self::place_retained_run(
            &mut self.glyph_run_arena,
            device,
            start,
            self.glyph_atlas.generation(),
            self.glyph_run_frame,
        )?;
        self.glyph_gpu_run_cache.put(key, Rc::clone(&run));
        Some(run)
    }

    pub(crate) fn append_text_glyph_draws(
        &mut self,
        (text_draw, logical): (&TextDraw, (Rect, f32)),
        (viewport, depth): (ViewportUniformParams, PassDepth),
        root_scale: f32,
        glyph_instances: &mut GlyphInstances,
        glyph_cmds: &mut GlyphCmdSink<'_>,
        upload: &mut FrameUploads<'_>,
    ) -> bool {
        if !text_draw.static_motion() {
            return false;
        }
        self.item_cache.sync_atlas(self.glyph_atlas.generation());
        match self
            .item_cache
            .lookup(text_draw, logical.0, &viewport, root_scale)
        {
            TextItemHit::Exact(exact) => {
                upload.stats.record_text_item_exact_hit();
                emit_exact_text_hit(
                    exact,
                    &self.glyph_atlas,
                    viewport,
                    glyph_instances,
                    glyph_cmds,
                    upload.stats,
                );
                true
            }
            TextItemHit::Content(slot) => {
                match emit_cached_text_run(
                    (&mut self.item_cache, slot),
                    &self.glyph_atlas,
                    (text_draw, logical),
                    (&viewport, root_scale),
                    GlyphEmitOut {
                        instances: glyph_instances,
                        cmds: glyph_cmds,
                        hit_stats: Some(upload.stats),
                    },
                ) {
                    CachedEmit::Done => {
                        upload.stats.record_text_item_shifted_hit();
                        true
                    }
                    CachedEmit::Fallback => self.append_text_glyph_draws_miss(
                        (text_draw, logical),
                        (viewport, depth),
                        root_scale,
                        glyph_instances,
                        glyph_cmds,
                        upload,
                    ),
                }
            }
            TextItemHit::Miss => self.append_text_glyph_draws_miss(
                (text_draw, logical),
                (viewport, depth),
                root_scale,
                glyph_instances,
                glyph_cmds,
                upload,
            ),
        }
    }

    #[cold]
    #[inline(never)]
    pub(crate) fn append_retained_text_glyph_draws(
        &mut self,
        text_and_logical: (&TextDraw, (Rect, f32)),
        viewport_depth: (ViewportUniformParams, PassDepth),
        root_scale: f32,
        glyph_instances: &mut GlyphInstances,
        glyph_cmds: &mut Vec<GlyphDrawCmd>,
        upload: &mut FrameUploads<'_>,
    ) -> bool {
        if !text_and_logical.0.static_motion() || text_and_logical.0.has_gradient() {
            return false;
        }
        self.item_cache.sync_atlas(self.glyph_atlas.generation());
        let mut sink = GlyphCmdSink::new(glyph_cmds);
        self.append_text_glyph_draws_miss(
            text_and_logical,
            viewport_depth,
            root_scale,
            glyph_instances,
            &mut sink,
            upload,
        )
    }

    fn item_cacheable(
        &self,
        text_draw: &TextDraw,
        origin: [f32; 2],
        written: usize,
        viewport: ViewportUniformParams,
    ) -> bool {
        !self.in_retained_span
            && !self.item_cache.stores_suppressed()
            && (written < RETAINED_TEXT_GLYPH_RUN_MIN_QUADS || clip_needs_cut(text_draw, viewport))
            && origin[0].abs() < MAX_EXACT_ORIGIN
            && origin[1].abs() < MAX_EXACT_ORIGIN
            && text_draw.node_id.0 < MAX_INDEXED_NODE_ID
    }

    fn emit_whole_shared_run(
        &mut self,
        (text_draw, logical, origin, bounds): (&TextDraw, Rect, [f32; 2], GlyphRunBounds),
        (written, scissor): (usize, SharedGlyphScissor),
        (viewport, root_scale): (ViewportUniformParams, f32),
        (instances, cmds): (&GlyphInstances, &mut GlyphCmdSink<'_>),
    ) {
        let drawn = instances.plain.len() - written..instances.plain.len();
        let at = [origin[0], origin[1], origin[0], origin[1]];
        let kind = GlyphQuads::plain_at(at, viewport.offset);
        let exact = record_shared_glyph_cmd(
            &self.glyph_atlas,
            (drawn.clone(), kind),
            (scissor, viewport),
            cmds,
        );
        if self.item_cacheable(text_draw, origin, written, viewport) {
            let item = store_text_item(text_draw, logical, (viewport, root_scale), origin, bounds);
            let quads = RunQuads::Listed(&instances.plain[drawn]);
            self.item_cache.store(&item, quads, exact);
        }
    }

    fn try_draw_unclipped_interior(
        &mut self,
        (text_draw, logical, raster_rect, reach): (&TextDraw, Rect, Rect, Rect),
        (bounds, written): (GlyphRunBounds, usize),
        (viewport, root_scale): (ViewportUniformParams, f32),
        (instances, cmds): (&GlyphInstances, &mut GlyphCmdSink<'_>),
    ) -> bool {
        let origin = [raster_rect.x, raster_rect.y];
        let covered = bounds.at(origin);
        if !unclipped_interior_fits(reach, covered, bounds, written, viewport.offset) {
            return false;
        }
        self.emit_whole_shared_run(
            (text_draw, logical, origin, bounds),
            (written, SharedGlyphScissor::Unclipped(covered)),
            (viewport, root_scale),
            (instances, cmds),
        );
        true
    }

    #[cold]
    #[inline(never)]
    fn finish_clipped_or_fallback_run(
        &mut self,
        (text_draw, logical, raster_rect, reach): (&TextDraw, Rect, Rect, Rect),
        (scissor, edges): (PreparedScissor, Option<[f32; 4]>),
        (bounds, quads, written): (GlyphRunBounds, WrittenQuads, usize),
        (viewport, root_scale): (ViewportUniformParams, f32),
        (instances, cmds): (&mut GlyphInstances, &mut GlyphCmdSink<'_>),
    ) {
        let (scissor, edges) = match scissor {
            PreparedScissor::Clipped(scissor) => (scissor, edges),
            PreparedScissor::Unclipped => {
                let Some(scissor) = text_draw_scissor(text_draw, reach, root_scale, viewport)
                else {
                    if let WrittenQuads::Frame(start) = quads {
                        instances.plain.truncate(start);
                    }
                    return;
                };
                let edges = glyph_cut_edges(text_draw.clip(), scissor, viewport, root_scale);
                (scissor, edges)
            }
        };
        let run = SharedRun {
            text_draw,
            logical,
            raster_rect,
            reach,
            bounds,
            scissor,
            edges,
            quads,
        };
        self.draw_shared_run(&run, written, (viewport, root_scale), (instances, cmds));
    }

    #[cold]
    #[inline(never)]
    fn try_emit_long_run(
        &mut self,
        key: TextGlyphRunCacheKey,
        (text_draw, raster_rect, reach, text_scale): (&TextDraw, Rect, Rect, f32),
        (scissor, viewport, depth, root_scale): (
            PreparedScissor,
            ViewportUniformParams,
            PassDepth,
            f32,
        ),
        (glyph_instances, glyph_cmds): (&mut GlyphInstances, &mut GlyphCmdSink<'_>),
        upload: &mut FrameUploads<'_>,
    ) -> bool {
        let origin = [raster_rect.x, raster_rect.y];
        let Some(kind) = upload
            .pipelines
            .retained_glyph_quads(depth, viewport, origin)
        else {
            return false;
        };
        if let Some(run) =
            self.retain_text_glyph_run(key, (text_draw, raster_rect, text_scale), upload)
        {
            let Some(scissor) = scissor.resolve(text_draw, reach, viewport, root_scale) else {
                return true;
            };
            let instances = run.span.instances();
            GlyphDrawCmd::push_retained(
                glyph_cmds.cmds,
                (run, instances, kind),
                (viewport, raster_rect, scissor),
                &self.glyph_atlas,
            );
            return true;
        }
        text_draw.layout.line_count() >= 2
            && viewport.transform.is_identity()
            && emit_changing_paragraph(
                self,
                key,
                ParagraphDrawInput {
                    text_draw,
                    raster_rect,
                    reach,
                    text_scale,
                    scissor,
                    viewport,
                    kind,
                    root_scale,
                },
                glyph_instances,
                glyph_cmds,
                upload,
            )
    }

    #[inline(never)]
    fn append_text_glyph_draws_miss(
        &mut self,
        (text_draw, logical): (&TextDraw, (Rect, f32)),
        (viewport, depth): (ViewportUniformParams, PassDepth),
        root_scale: f32,
        glyph_instances: &mut GlyphInstances,
        glyph_cmds: &mut GlyphCmdSink<'_>,
        upload: &mut FrameUploads<'_>,
    ) -> bool {
        let (_, raster_rect, _, text_scale, _) =
            text_raster_geometry_at(text_draw, logical, root_scale);
        // The glyphs draw only in their reach, which the text's damage covers.
        let reach = text_draw.glyph_reach(raster_rect, text_scale);
        let Some(scissor) = PreparedScissor::of(text_draw, reach, viewport, root_scale) else {
            return true;
        };
        let long_run = (text_draw.layout.glyph_count() >= RETAINED_TEXT_GLYPH_RUN_MIN_QUADS
            && !self.in_retained_span
            && !clip_needs_cut(text_draw, viewport))
        .then(|| text_glyph_run_cache_key(text_draw, raster_rect, text_scale));
        if let Some(key) = long_run
            && self.try_emit_long_run(
                key,
                (text_draw, raster_rect, reach, text_scale),
                (scissor, viewport, depth, root_scale),
                (glyph_instances, glyph_cmds),
                upload,
            )
        {
            return true;
        }
        let origin = [raster_rect.x, raster_rect.y];
        let (edges, whole) =
            scissor.cut_edges_and_whole(text_draw.clip(), reach, viewport, root_scale);
        let text = (text_draw, raster_rect, text_scale);
        let (quads, bounds) = if whole {
            let quads = &mut glyph_instances.plain;
            (
                WrittenQuads::Frame(quads.len()),
                self.write_glyphs(text, origin, quads, upload),
            )
        } else {
            (
                WrittenQuads::Cache(self.item_cache.quads().len()),
                self.write_cached_glyphs(text, origin, upload),
            )
        };
        let Some(bounds) = bounds else {
            return false;
        };
        let written = match quads {
            WrittenQuads::Frame(start) => glyph_instances.plain.len() - start,
            WrittenQuads::Cache(start) => self.item_cache.quads().len() - start,
        };
        if let Some(key) = long_run
            && written >= RETAINED_TEXT_GLYPH_RUN_MIN_QUADS
        {
            self.drawn_glyph_runs.put(key.0);
        }
        if matches!(scissor, PreparedScissor::Unclipped)
            && self.try_draw_unclipped_interior(
                (text_draw, logical.0, raster_rect, reach),
                (bounds, written),
                (viewport, root_scale),
                (glyph_instances, glyph_cmds),
            )
        {
            return true;
        }
        self.finish_clipped_or_fallback_run(
            (text_draw, logical.0, raster_rect, reach),
            (scissor, edges),
            (bounds, quads, written),
            (viewport, root_scale),
            (glyph_instances, glyph_cmds),
        );
        true
    }

    // Draws the `written` quads of `run`: as they are when it shows whole, and
    // else the parts of them that show.
    fn draw_shared_run(
        &mut self,
        run: &SharedRun<'_>,
        written: usize,
        (viewport, root_scale): (ViewportUniformParams, f32),
        (instances, cmds): (&mut GlyphInstances, &mut GlyphCmdSink<'_>),
    ) {
        let SharedRun {
            text_draw,
            logical,
            raster_rect,
            reach,
            bounds,
            scissor,
            edges,
            quads,
        } = *run;
        let origin = [raster_rect.x, raster_rect.y];
        let covered = bounds.at(origin);
        let whole = matches!(quads, WrittenQuads::Frame(_))
            && within_edges(covered, edges)
            && bounds.within_viewport(raster_rect, text_draw.clip(), viewport, root_scale);
        if whole {
            // The quads sit at whole pixels from the run's origin, which then
            // decides their alignment, and their extent is the run's bounds.
            let mut extent = GlyphExtent::EMPTY;
            extent.add(covered);
            self.emit_whole_shared_run(
                (text_draw, logical, origin, bounds),
                (written, SharedGlyphScissor::Clipped(extent, scissor)),
                (viewport, root_scale),
                (instances, cmds),
            );
            return;
        }
        let start = match quads {
            WrittenQuads::Cache(start) => start,
            WrittenQuads::Frame(start) => {
                let cached = self.item_cache.quads();
                let tail = cached.len();
                cached.extend(instances.plain.drain(start..));
                tail
            }
        };
        let cut = RunCut {
            clip: text_draw.clip(),
            raster_rect,
            bounds,
            scissor,
            edges,
        };
        // Retained spans compile their glyphs directly into an immutable GPU
        // buffer and never look up `item_cache` on replay; skip populating it
        // during compilation so large static walls do not duplicate every
        // text's quads on the CPU heap.
        // A long run is retained from its second frame on, unless it is cut.
        let slot = self
            .item_cacheable(text_draw, origin, written, viewport)
            .then(|| {
                let item =
                    store_text_item(text_draw, logical, (viewport, root_scale), origin, bounds);
                self.item_cache.store(&item, RunQuads::Tail(start), None)
            })
            .flatten();
        let space = (viewport, root_scale, &self.glyph_atlas);
        let mut out = GlyphEmitOut {
            instances,
            cmds,
            hit_stats: None,
        };
        match slot {
            Some(slot) => emit_clipped_or_turned_from_slot(
                (&mut self.item_cache, slot, [0.0, 0.0]),
                (text_draw, logical, reach, cut),
                space,
                out,
            ),
            None => {
                let quads = &self.item_cache.quads()[start..];
                emit_cut_run((quads, [0.0, 0.0]), cut, space, &mut out);
                self.item_cache.quads().truncate(start);
            }
        }
    }

    /// Appends `text_draw` as a rasterized image if `viewport` shows it.
    pub(crate) fn append_text_image_draw_cmds(
        &mut self,
        text_draw: &TextDraw,
        space: DrawSpace,
        (images, textures): (&mut ImageBatch, &mut ImageTextures),
        upload: &mut FrameUploads<'_>,
    ) -> Result<(), String> {
        let (viewport, root_scale) = (space.viewport, space.scale);
        let Some((logical_rect, raster_rect, clip, text_scale, static_text_motion)) =
            text_raster_geometry_for_draw(text_draw, root_scale)
        else {
            return Ok(());
        };
        if !draw_rect_is_visible_in_viewport(logical_rect, clip, viewport, root_scale) {
            return Ok(());
        }

        let source_draw = text_draw;
        let source_raster_rect =
            text_image_raster_rect(text_draw, raster_rect, clip, viewport, root_scale);
        let source_origin = Point::new(raster_rect.x, raster_rect.y);

        let mut state = default_hash::new();
        super::hash_text_draw_for_cache(source_draw, source_raster_rect, text_scale, &mut state);
        super::hash_text_raster_geometry_for_cache(
            source_raster_rect,
            static_text_motion,
            &mut state,
        );
        let mut cache_key = TextImageCacheKey(state.finish());
        // A part of the text rasterizes its glyphs from the text's corner.
        let mut state = default_hash::new();
        cache_key.0.hash(&mut state);
        (source_origin.x - source_raster_rect.x)
            .to_bits()
            .hash(&mut state);
        (source_origin.y - source_raster_rect.y)
            .to_bits()
            .hash(&mut state);
        cache_key = TextImageCacheKey(state.finish());
        let image = if let Some(image) = self.image_cache.get(cache_key) {
            upload
                .stats
                .record_text_image_cache_hit(image.width(), image.height());
            image.clone()
        } else {
            let Some(image) = self.rasterize_text_draw_to_image(
                source_draw,
                source_raster_rect,
                source_origin,
                text_scale,
            ) else {
                return Ok(());
            };
            upload
                .stats
                .record_text_image_cache_miss(image.width(), image.height());
            self.image_cache.put(cache_key, image.clone());
            image
        };

        let draw_origin = if static_text_motion {
            Point::new(
                source_raster_rect.x / root_scale,
                source_raster_rect.y / root_scale,
            )
        } else {
            Point::new(logical_rect.x, logical_rect.y)
        };
        let draw_rect = Rect {
            x: draw_origin.x,
            y: draw_origin.y,
            width: image.width() as f32 / root_scale,
            height: image.height() as f32 / root_scale,
        };
        images.push_bitmap(
            &image,
            (draw_rect, clip),
            sampling_under(ImageSampling::Nearest, viewport.transform),
            space,
            (textures, upload),
        )
    }
}
