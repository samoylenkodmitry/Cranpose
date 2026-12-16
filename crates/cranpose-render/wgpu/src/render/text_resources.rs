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
    glyph_mask::GlyphMaskCache,
    text_atlas::{AtlasGlyph, collect_solid_text_atlas_run},
    text_canvas::TextPixels,
    text_raster::rasterize_text,
};
use cranpose_ui_graphics::{FxHasher, ImageBitmap, ImageSampling, Point, Rect};

use super::{
    DrawSpace, FrameUploads, GlyphDrawCmd, GlyphExtent, GlyphInstances, GlyphQuads, GlyphRunBounds,
    GlyphRunQuads, GlyphSamplers, ImageBatch, ImageTextures, MAX_TEXT_GLYPH_GPU_RUN_CACHE_ITEMS,
    MAX_TEXT_GLYPH_MASK_CACHE_ITEMS, MAX_TEXT_IMAGE_CACHE_ITEMS, MIN_TEXT_GLYPH_RUN_CACHE_ITEMS,
    PassDepth, RETAINED_TEXT_GLYPH_RUN_MIN_QUADS, TEXT_GLYPH_GPU_RUN_IDLE_FRAMES,
    TEXT_GLYPH_RUN_IDLE_FRAMES, TextGlyphRunDraw, TextGlyphRunLookup, TurnedGlyph,
    ViewportUniformParams, draw_rect_is_visible_in_viewport, for_each_visible_glyph,
    glyph_atlas::{GlyphAtlasEntry, TextGlyphAtlas},
    glyph_cut_edges, glyph_rect_aligned, log_text_atlas_fallback, sampling_under,
    text_glyph_cache::{
        CachedEmit, CachedGpuTextGlyphRun, CachedTextGlyphRun, CachedTextImage,
        DIRECT_ADMIT_TEXT_GLYPH_RUNS, GlyphEmitOut, RECENT_GLYPH_RUN_KEYS_SLOTS, RunGlyphSource,
        TextGlyphRunCacheKey, TextImageCacheKey, emit_cached_text_run,
        emit_clipped_or_turned_from_slot, emit_exact_text_hit, evict_idle_runs, keep_run_slices,
        record_shared_glyph_cmd, text_draw_scissor,
    },
    text_item_cache::{
        MAX_EXACT_ORIGIN, MAX_INDEXED_NODE_ID, StoreTextItem, TextItemCache, TextItemHit,
    },
    text_raster_geometry_at, text_raster_geometry_for_draw,
};
use crate::{
    frame_graph::UploadMode,
    glyph_run::{RunGlyphScratch, RunGlyphs},
    glyph_run_arena::GlyphRunArena,
    gpu_stats::FrameStats,
    rc_slice_pool::{RcSlicePool, SliceSink},
    scene::TextDraw,
};

pub(crate) struct TextResources {
    pub(super) image_cache: BoundedLruCache<TextImageCacheKey, CachedTextImage>,
    pub(super) glyph_atlas: TextGlyphAtlas,
    pub(super) glyph_run_cache: BoundedLruCache<TextGlyphRunCacheKey, CachedTextGlyphRun>,
    recent_glyph_run_keys: RecentHashes<4>,
    pub(super) glyph_gpu_run_cache:
        BoundedLruCache<TextGlyphRunCacheKey, Rc<CachedGpuTextGlyphRun>>,
    pub(super) glyph_run_arena: GlyphRunArena,
    pub(super) glyph_run_frame: u64,
    pub(super) glyph_runs_drawn: usize,
    pub(super) glyph_mask_cache: GlyphMaskCache,
    pub(super) scratch_glyph_run: Vec<AtlasGlyph>,
    pub(super) scratch_glyph_entries: Vec<GlyphAtlasEntry>,
    pub(super) run_glyph_scratch: RunGlyphScratch,
    spare_entries: RcSlicePool<GlyphAtlasEntry>,
    glyph_runs_collected: usize,
    item_cache: TextItemCache,
    pub(crate) in_retained_span: bool,
}

impl TextResources {
    pub(super) fn new(glyph_atlas: TextGlyphAtlas, copy_free: UploadMode) -> Self {
        Self {
            image_cache: BoundedLruCache::with_capacity_at_least_one(MAX_TEXT_IMAGE_CACHE_ITEMS),
            glyph_atlas,
            glyph_run_cache: BoundedLruCache::with_capacity_at_least_one(
                MIN_TEXT_GLYPH_RUN_CACHE_ITEMS,
            ),
            recent_glyph_run_keys: RecentHashes::new(RECENT_GLYPH_RUN_KEYS_SLOTS),
            glyph_gpu_run_cache: BoundedLruCache::with_capacity_at_least_one(
                MAX_TEXT_GLYPH_GPU_RUN_CACHE_ITEMS,
            ),
            glyph_run_arena: GlyphRunArena::new(copy_free),
            glyph_run_frame: 0,
            glyph_runs_drawn: 0,
            glyph_mask_cache: GlyphMaskCache::with_capacity_at_least_one(
                MAX_TEXT_GLYPH_MASK_CACHE_ITEMS,
            ),
            scratch_glyph_run: Vec::new(),
            scratch_glyph_entries: Vec::new(),
            run_glyph_scratch: RunGlyphScratch::default(),
            spare_entries: RcSlicePool::default(),
            glyph_runs_collected: 0,
            item_cache: TextItemCache::default(),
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
        self.glyph_mask_cache.begin_frame();
        self.item_cache.begin_frame(self.glyph_atlas.generation());
        let demand = std::mem::take(&mut self.glyph_runs_drawn).saturating_mul(2);
        self.glyph_run_cache.set_cap(
            std::num::NonZeroUsize::new(demand.max(MIN_TEXT_GLYPH_RUN_CACHE_ITEMS))
                .unwrap_or(std::num::NonZeroUsize::MIN),
        );
        evict_idle_runs(
            &mut self.glyph_gpu_run_cache,
            frame,
            (TEXT_GLYPH_GPU_RUN_IDLE_FRAMES, |run| run.last_frame.get()),
            drop,
        );
        let (scratch, entries) = (&mut self.run_glyph_scratch, &mut self.spare_entries);
        evict_idle_runs(
            &mut self.glyph_run_cache,
            frame,
            (TEXT_GLYPH_RUN_IDLE_FRAMES, |run| run.last_frame.get()),
            |run| keep_run_slices(run, scratch, entries),
        );
        // After a frame that collected no run the texts rest: the slices kept
        // for new runs go with the runs that left.
        if std::mem::take(&mut self.glyph_runs_collected) == 0 {
            self.run_glyph_scratch.clear_spares();
            self.spare_entries.clear();
            if self.glyph_run_cache.is_empty() {
                self.recent_glyph_run_keys.clear();
            }
        }
        self.glyph_run_arena.begin_frame();
        let evacuating = self.glyph_run_arena.evacuating();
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

    // The part of `text_draw`'s raster rect to rasterize: its glyphs' reach,
    // of which a static text cut by `clip` rasterizes only the part the clip
    // shows, its glyphs outside skipped.
    fn text_image_raster_rect(
        text_draw: &TextDraw,
        raster_rect: Rect,
        clip: Option<Rect>,
        root_scale: f32,
    ) -> Rect {
        super::text_glyph_cache::text_image_raster_rect(text_draw, raster_rect, clip, root_scale)
    }

    fn text_glyph_run(
        &mut self,
        text_draw: &TextDraw,
        raster_rect: Rect,
        text_scale: f32,
        run_key: TextGlyphRunCacheKey,
        collected_run: &mut Vec<AtlasGlyph>,
        frame_stats: &FrameStats,
    ) -> Option<TextGlyphRunLookup> {
        let atlas_generation = self.glyph_atlas.generation();
        let frame = self.glyph_run_frame;
        self.glyph_runs_drawn += 1;
        if let Some(cached) = self.glyph_run_cache.get(&run_key) {
            cached.last_frame.set(frame);
            return Some(TextGlyphRunLookup::Cached {
                glyphs: cached.glyphs.clone(),
                bounds: cached.bounds,
                entries: (cached.atlas_generation == atlas_generation)
                    .then(|| cached.atlas_entries.as_ref().map(Rc::clone))
                    .flatten(),
            });
        }
        collected_run.clear();
        let Some(ink) = collect_solid_text_atlas_run(
            text_draw.raster_request(raster_rect, text_scale),
            &mut self.glyph_mask_cache,
            collected_run,
        ) else {
            log_text_atlas_fallback(text_draw);
            return None;
        };
        let bounds = GlyphRunBounds::from(ink);
        let admit = collected_run.len() >= RETAINED_TEXT_GLYPH_RUN_MIN_QUADS
            || self.glyph_run_cache.len() < DIRECT_ADMIT_TEXT_GLYPH_RUNS
            || self.recent_glyph_run_keys.contains(run_key.0);
        if !admit {
            if !super::text_glyph_cache::collected_fits_u16(collected_run) {
                log_text_atlas_fallback(text_draw);
                return None;
            }
            self.recent_glyph_run_keys.put(run_key.0);
            frame_stats.record_text_glyph_run_collected();
            self.glyph_runs_collected += 1;
            return Some(TextGlyphRunLookup::Collected {
                admitted: false,
                bounds,
            });
        }
        let Some(glyphs) =
            RunGlyphs::of(collected_run.iter().copied(), &mut self.run_glyph_scratch)
        else {
            log_text_atlas_fallback(text_draw);
            return None;
        };
        frame_stats.record_text_glyph_run_collected();
        self.glyph_runs_collected += 1;
        // A run this frame drew stays: the cache grows rather than evict it.
        let cache = &mut self.glyph_run_cache;
        if cache.len() == cache.cap().get()
            && cache
                .peek_lru()
                .is_some_and(|(_, run)| run.last_frame.get() == frame)
        {
            cache.set_cap(cache.cap().saturating_add(cache.len()));
        }
        if let Some(evicted) = self.glyph_run_cache.put(
            run_key,
            CachedTextGlyphRun {
                glyphs,
                bounds,
                atlas_entries: None,
                atlas_generation: 0,
                last_frame: Cell::new(frame),
            },
        ) {
            keep_run_slices(
                evicted,
                &mut self.run_glyph_scratch,
                &mut self.spare_entries,
            );
        }
        Some(TextGlyphRunLookup::Collected {
            admitted: true,
            bounds,
        })
    }

    pub(super) fn ensure_retained_text_glyph_run(
        &mut self,
        cache_key: TextGlyphRunCacheKey,
        quads: GlyphRunQuads<'_>,
        device: &wgpu::Device,
    ) -> bool {
        let atlas_generation = self.glyph_atlas.generation();
        if self
            .glyph_gpu_run_cache
            .peek(&cache_key)
            .is_some_and(|cached| cached.atlas_generation == atlas_generation)
        {
            return true;
        }

        let Some(span) = self
            .glyph_run_arena
            .insert(device, quads.instances_at([0.0, 0.0]))
        else {
            return false;
        };
        self.glyph_gpu_run_cache.put(
            cache_key,
            Rc::new(CachedGpuTextGlyphRun {
                span,
                atlas_generation,
                last_frame: Cell::new(self.glyph_run_frame),
            }),
        );
        true
    }

    fn glyph_atlas_entry_for_cached(
        &mut self,
        glyph: &AtlasGlyph,
        frame_stats: &FrameStats,
    ) -> Option<GlyphAtlasEntry> {
        let entry = self.glyph_atlas.entry(glyph)?;
        frame_stats.record_text_glyph_atlas_hits(1);
        Some(entry)
    }

    /// Writes the glyphs the pass placed in the atlas to its texture, ahead
    /// of the submit that draws them.
    pub(crate) fn flush_glyph_uploads(&mut self, upload: &mut FrameUploads<'_>) {
        self.glyph_atlas.flush_uploads(upload.queue, upload.stats);
    }

    // The atlas entry of `glyph`, its mask uploaded from the mask cache when
    // the atlas lacks it. An atlas that fills is reset and the run fails.
    #[cfg_attr(not(target_arch = "wasm32"), cold, inline(never))]
    pub(super) fn glyph_atlas_entry_for(
        &mut self,
        glyph: &AtlasGlyph,
        upload: &mut FrameUploads<'_>,
    ) -> Result<GlyphAtlasEntry, String> {
        if let Some(entry) = self.glyph_atlas_entry_for_cached(glyph, upload.stats) {
            return Ok(entry);
        }
        let Some(mask) = self.glyph_mask_cache.cached(&glyph.key) else {
            return Err("text glyph placement has no retained raster mask".to_string());
        };
        if let Some(entry) = self.glyph_atlas.upload_glyph((glyph, mask), upload.stats) {
            return Ok(entry);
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
        Err("text glyph atlas filled and was reset".to_string())
    }

    fn fill_text_glyph_entries(
        &mut self,
        cached_glyph_run: Option<&RunGlyphs>,
        collected_run: &[AtlasGlyph],
        mut entries: SliceSink<'_, GlyphAtlasEntry>,
        upload: &mut FrameUploads<'_>,
    ) -> Result<(), String> {
        #[cfg(not(target_arch = "wasm32"))]
        let needed = cached_glyph_run.map_or(collected_run.len(), |run| run.iter().len());
        #[cfg(not(target_arch = "wasm32"))]
        entries.reserve(needed);
        for attempt in 0..2 {
            let gen_before = self.glyph_atlas.generation();
            entries.clear();
            #[cfg(not(target_arch = "wasm32"))]
            let mut hits = 0u32;
            let mut place = |glyph: &AtlasGlyph| {
                #[cfg(not(target_arch = "wasm32"))]
                let entry = match self.glyph_atlas.entry(glyph) {
                    Some(entry) => {
                        hits = hits.saturating_add(1);
                        entry
                    }
                    None => self.glyph_atlas_entry_for(glyph, upload)?,
                };
                #[cfg(target_arch = "wasm32")]
                let entry = self.glyph_atlas_entry_for(glyph, upload)?;
                entries.push(entry);
                Ok(())
            };
            let filled = match cached_glyph_run {
                Some(run) => run.iter().try_for_each(|glyph| place(&glyph)),
                None => collected_run.iter().try_for_each(place),
            };
            #[cfg(not(target_arch = "wasm32"))]
            if hits > 0 {
                upload.stats.record_text_glyph_atlas_hits(hits);
            }
            match filled {
                Ok(()) => return Ok(()),
                Err(_) if attempt == 0 && self.glyph_atlas.generation() != gen_before => {
                    self.item_cache.sync_atlas(self.glyph_atlas.generation());
                }
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    // `whole_uncut` says every quad shows whole and uncut, on the pixel grid.
    fn append_text_glyph_quad_run(
        source_raster_rect: Rect,
        quads: GlyphRunQuads<'_>,
        (clip, cut, whole_uncut): (Option<Rect>, Option<[f32; 4]>, bool),
        space: DrawSpace,
        glyph_instances: &mut GlyphInstances,
        hits: Option<&FrameStats>,
    ) -> (GlyphQuads, GlyphExtent) {
        let (viewport, root_scale) = (space.viewport, space.scale);
        let start = glyph_instances.lens();
        let mut extent = GlyphExtent::EMPTY;
        let origin = [source_raster_rect.x, source_raster_rect.y];
        let kind = if whole_uncut {
            // The quads sit at whole pixels from the run's origin, which then
            // decides their alignment, and their extent is the run's bounds.
            glyph_instances.plain.extend(quads.instances_at(origin));
            extent.add(quads.bounds.at(origin));
            GlyphQuads::plain_at(
                [origin[0], origin[1], origin[0], origin[1]],
                viewport.offset,
            )
        } else if viewport.transform.is_identity() {
            let plain = &mut glyph_instances.plain;
            let mut aligned = true;
            for_each_visible_glyph(
                source_raster_rect,
                quads,
                (clip, cut),
                viewport,
                root_scale,
                |glyph| {
                    aligned &= glyph_rect_aligned(glyph.rect, viewport.offset);
                    extent.add(glyph.rect);
                    plain.push(glyph);
                },
            );
            if aligned {
                GlyphQuads::Aligned
            } else {
                GlyphQuads::Plain
            }
        } else {
            let turn = viewport.transform;
            let turned = &mut glyph_instances.turned;
            for_each_visible_glyph(
                source_raster_rect,
                quads,
                (clip, cut),
                viewport,
                root_scale,
                |glyph| turned.push(TurnedGlyph::new(glyph, turn)),
            );
            GlyphQuads::Turned
        };
        let end = glyph_instances.lens();
        let appended = (end.0 - start.0) + (end.1 - start.1);
        if let Some(stats) = hits {
            stats.record_text_glyph_atlas_hits(u32::try_from(appended).unwrap_or(u32::MAX));
        }
        (kind, extent)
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

    pub(super) fn emit_retained_text_glyph_run_if_ready(
        &mut self,
        cache_key: TextGlyphRunCacheKey,
        quads: GlyphRunQuads<'_>,
        (viewport, depth, source_raster_rect): (ViewportUniformParams, PassDepth, Rect),
        scissor: (u32, u32, u32, u32),
        glyph_cmds: &mut Vec<GlyphDrawCmd>,
        upload: &mut FrameUploads<'_>,
    ) -> bool {
        let Some(kind) = upload.pipelines.retained_glyph_quads(
            depth,
            viewport,
            [source_raster_rect.x, source_raster_rect.y],
        ) else {
            return false;
        };
        let Some(run) = self.retained_text_glyph_run(cache_key).or_else(|| {
            self.ensure_retained_text_glyph_run(cache_key, quads, &upload.pipelines.device)
                .then(|| self.retained_text_glyph_run(cache_key))
                .flatten()
        }) else {
            return false;
        };
        let aligned = kind == GlyphQuads::Aligned;
        let hits = u32::try_from(quads.len()).unwrap_or(u32::MAX);
        upload.stats.record_text_glyph_atlas_hits(hits);
        glyph_cmds.push(GlyphDrawCmd::retained(
            (
                run,
                Self::retained_glyph_viewport(viewport, source_raster_rect),
                aligned,
            ),
            scissor,
            self.glyph_atlas.bind_group(viewport.transform),
        ));
        true
    }

    pub(crate) fn append_text_glyph_draws(
        &mut self,
        (text_draw, logical): (&TextDraw, (Rect, f32)),
        (viewport, depth): (ViewportUniformParams, PassDepth),
        root_scale: f32,
        glyph_instances: &mut GlyphInstances,
        glyph_cmds: &mut Vec<GlyphDrawCmd>,
        upload: &mut FrameUploads<'_>,
    ) -> bool {
        if !text_draw.text.static_motion() {
            return false;
        }
        self.item_cache.sync_atlas(self.glyph_atlas.generation());
        match self
            .item_cache
            .lookup(text_draw, logical.0, viewport, root_scale)
        {
            TextItemHit::Exact(exact) => {
                self.glyph_runs_drawn += 1;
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
                    (viewport, root_scale),
                    GlyphEmitOut {
                        instances: glyph_instances,
                        cmds: glyph_cmds,
                        hit_stats: Some(upload.stats),
                    },
                ) {
                    CachedEmit::Done => {
                        self.glyph_runs_drawn += 1;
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
        if !text_and_logical.0.text.static_motion() || text_and_logical.0.text.gradient() {
            return false;
        }
        self.item_cache.sync_atlas(self.glyph_atlas.generation());
        self.append_text_glyph_draws_miss(
            text_and_logical,
            viewport_depth,
            root_scale,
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
        glyph_cmds: &mut Vec<GlyphDrawCmd>,
        upload: &mut FrameUploads<'_>,
    ) -> bool {
        let (_, raster_rect, _, text_scale, _) =
            text_raster_geometry_at(text_draw, logical, root_scale);
        let run_key = Self::text_glyph_run_cache_key(text_draw, raster_rect, text_scale);
        let mut collected_run = std::mem::take(&mut self.scratch_glyph_run);
        let mut generated_entries = std::mem::take(&mut self.scratch_glyph_entries);
        let initial_instance_len = glyph_instances.lens();
        let initial_cmd_len = glyph_cmds.len();
        let drew = self
            .text_glyph_run(
                text_draw,
                raster_rect,
                text_scale,
                run_key,
                &mut collected_run,
                upload.stats,
            )
            .is_some_and(|run| {
                self.append_text_glyph_run(
                    TextGlyphRunDraw {
                        text_draw,
                        logical_rect: logical.0,
                        raster_rect,
                        run_key,
                        run,
                    },
                    (viewport, depth, root_scale),
                    (&collected_run, &mut generated_entries),
                    glyph_instances,
                    glyph_cmds,
                    upload,
                )
            });
        self.scratch_glyph_run = collected_run;
        self.scratch_glyph_entries = generated_entries;
        if !drew {
            glyph_instances.truncate(initial_instance_len);
            glyph_cmds.truncate(initial_cmd_len);
        }
        drew
    }

    fn append_text_glyph_run(
        &mut self,
        draw: TextGlyphRunDraw<'_>,
        (viewport, depth, root_scale): (ViewportUniformParams, PassDepth, f32),
        (collected_run, generated_entries): (&[AtlasGlyph], &mut Vec<GlyphAtlasEntry>),
        glyph_instances: &mut GlyphInstances,
        glyph_cmds: &mut Vec<GlyphDrawCmd>,
        upload: &mut FrameUploads<'_>,
    ) -> bool {
        // The glyphs draw only in their reach, which the text's damage covers.
        let Some(scissor) =
            text_draw_scissor(draw.text_draw, draw.raster_rect, root_scale, viewport)
        else {
            return true;
        };
        // A retained run's quads are uploaded whole: under a turn only the
        // shared path cuts them to a clip.
        let clip_needs_cut = !viewport.transform.is_identity() && draw.text_draw.clip.is_some();
        let (cached_glyphs, cached_entries, store_entries, bounds) = match draw.run {
            TextGlyphRunLookup::Cached {
                glyphs,
                bounds,
                entries,
            } => {
                if let Some(entries) = entries.as_ref()
                    && entries.len() >= RETAINED_TEXT_GLYPH_RUN_MIN_QUADS
                    && !self.in_retained_span
                    && !clip_needs_cut
                    && self.emit_retained_text_glyph_run_if_ready(
                        draw.run_key,
                        GlyphRunQuads {
                            glyphs: RunGlyphSource::Cached(&glyphs),
                            entries,
                            texel: self.glyph_atlas.texel(),
                            bounds,
                        },
                        (viewport, depth, draw.raster_rect),
                        scissor,
                        glyph_cmds,
                        upload,
                    )
                {
                    return true;
                }
                (Some(glyphs), entries, true, bounds)
            }
            TextGlyphRunLookup::Collected { admitted, bounds } => (None, None, admitted, bounds),
        };
        let entries_cached = cached_entries.is_some();
        let filled = match cached_entries {
            Some(entries) => Some(entries),
            None => match self.resolve_uncached_glyph_entries(
                (draw.run_key, store_entries),
                (cached_glyphs.as_ref(), collected_run),
                generated_entries,
                upload,
            ) {
                Ok(entries) => entries,
                Err(()) => return false,
            },
        };
        let glyphs = cached_glyphs.as_ref().map_or(
            RunGlyphSource::Collected(collected_run),
            RunGlyphSource::Cached,
        );
        let quads = GlyphRunQuads {
            glyphs,
            entries: filled.as_deref().unwrap_or(generated_entries.as_slice()),
            texel: self.glyph_atlas.texel(),
            bounds,
        };
        self.emit_and_cache_shared_run(
            (draw.text_draw, draw.logical_rect, draw.raster_rect, scissor),
            quads,
            (viewport, root_scale),
            GlyphEmitOut {
                instances: glyph_instances,
                cmds: glyph_cmds,
                hit_stats: entries_cached.then_some(&*upload.stats),
            },
        );
        true
    }

    fn resolve_uncached_glyph_entries(
        &mut self,
        (run_key, store): (TextGlyphRunCacheKey, bool),
        (cached, collected): (Option<&RunGlyphs>, &[AtlasGlyph]),
        generated: &mut Vec<GlyphAtlasEntry>,
        upload: &mut FrameUploads<'_>,
    ) -> Result<Option<Rc<[GlyphAtlasEntry]>>, ()> {
        let len = cached.map_or(collected.len(), |run| run.iter().len());
        let mut pooled = store.then(|| self.spare_entries.take(len)).flatten();
        let sink = SliceSink::from_pooled(&mut pooled, generated);
        if self
            .fill_text_glyph_entries(cached, collected, sink, upload)
            .is_err()
        {
            self.spare_entries.give_opt(pooled);
            return Err(());
        }
        if store && let Some(entry) = self.glyph_run_cache.get_mut(&run_key) {
            let saved = pooled
                .as_ref()
                .map_or_else(|| self.spare_entries.filled(generated), Rc::clone);
            entry.atlas_entries = Some(saved);
            entry.atlas_generation = self.glyph_atlas.generation();
        }
        Ok(pooled)
    }

    fn emit_and_cache_shared_run(
        &mut self,
        (text_draw, logical_rect, raster_rect, scissor): (&TextDraw, Rect, Rect, super::TargetRect),
        quads: GlyphRunQuads<'_>,
        (viewport, root_scale): (ViewportUniformParams, f32),
        out: GlyphEmitOut<'_>,
    ) {
        let cut = glyph_cut_edges(text_draw.clip, scissor, viewport, root_scale);
        let origin = [raster_rect.x, raster_rect.y];
        let bounds = quads.bounds.at(origin);
        let whole_uncut = viewport.transform.is_identity()
            && cut.is_none_or(|edges| {
                bounds[0] >= edges[0]
                    && bounds[1] >= edges[1]
                    && bounds[2] <= edges[2]
                    && bounds[3] <= edges[3]
            })
            && quads
                .bounds
                .within_viewport(raster_rect, text_draw.clip, viewport, root_scale);
        // Retained spans compile their glyphs directly into an immutable GPU
        // buffer and never look up `item_cache` on replay; skip populating it
        // during compilation so large static walls do not duplicate every
        // text's quads on the CPU heap.
        let cacheable = !self.in_retained_span
            && quads.len() < RETAINED_TEXT_GLYPH_RUN_MIN_QUADS
            && origin[0].abs() < MAX_EXACT_ORIGIN
            && origin[1].abs() < MAX_EXACT_ORIGIN
            && text_draw.node_id.0 < MAX_INDEXED_NODE_ID;
        let item = StoreTextItem {
            text_draw,
            logical: logical_rect,
            viewport,
            root_scale,
            base_origin: origin,
            run_bounds: [
                quads.bounds.min[0],
                quads.bounds.min[1],
                quads.bounds.max[0],
                quads.bounds.max[1],
            ],
        };
        if !whole_uncut
            && cacheable
            && let Some(slot) =
                self.item_cache
                    .store_run_iter(&item, quads.len(), quads.instances_at(origin))
        {
            emit_clipped_or_turned_from_slot(
                (&mut self.item_cache, slot, [0.0, 0.0]),
                (
                    text_draw,
                    logical_rect,
                    raster_rect,
                    quads.bounds,
                    scissor,
                    cut,
                ),
                (viewport, root_scale, &self.glyph_atlas),
                out,
            );
            return;
        }
        let instance_start = out.instances.len_for(viewport.transform);
        let (kind, extent) = Self::append_text_glyph_quad_run(
            raster_rect,
            quads,
            (text_draw.clip, cut, whole_uncut),
            DrawSpace {
                viewport,
                scale: root_scale,
            },
            out.instances,
            out.hit_stats,
        );
        let instance_end = out.instances.len_for(viewport.transform);
        let exact = record_shared_glyph_cmd(
            &self.glyph_atlas,
            (instance_start..instance_end, kind),
            (extent, scissor, viewport),
            out.cmds,
        )
        .filter(|_| whole_uncut);
        if whole_uncut && cacheable {
            self.item_cache.store_whole_plain(
                &item,
                &out.instances.plain[instance_start..instance_end],
                exact,
            );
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
            Self::text_image_raster_rect(text_draw, raster_rect, clip, root_scale);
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
        let image = if let Some(cached) = self.image_cache.get(&cache_key) {
            upload
                .stats
                .record_text_image_cache_hit(cached.image.width(), cached.image.height());
            cached.image.clone()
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
            self.image_cache.put(
                cache_key,
                CachedTextImage {
                    image: image.clone(),
                },
            );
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

    fn text_glyph_run_cache_key(
        text_draw: &TextDraw,
        raster_rect: Rect,
        text_scale: f32,
    ) -> TextGlyphRunCacheKey {
        super::text_glyph_cache::text_glyph_run_cache_key(text_draw, raster_rect, text_scale)
    }
}
