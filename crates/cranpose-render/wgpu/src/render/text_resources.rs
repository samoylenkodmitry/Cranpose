//! The renderer's text state: the caches from laid-out text to pixels, the
//! glyph atlas and the scratch the text draws reuse.

use std::{
    cell::Cell,
    hash::{Hash, Hasher},
    rc::Rc,
};

use cranpose_core::{collections::bounded_lru::BoundedLruCache, hash::default as default_hash};
use cranpose_render_common::{
    glyph_mask::GlyphMaskCache,
    text_atlas::{AtlasGlyph, collect_solid_text_atlas_run},
    text_canvas::TextPixels,
    text_raster::rasterize_text,
};
use cranpose_ui_graphics::{FxHasher, ImageBitmap, ImageSampling, Point, Rect};

use super::{
    DrawSpace, FrameUploads, GlyphAtlasSlotKey, GlyphDrawCmd, GlyphExtent, GlyphInstances,
    GlyphQuads, GlyphRunBounds, GlyphRunQuads, GlyphSamplers, ImageBatch, ImageTextures,
    MAX_TEXT_GLYPH_GPU_RUN_CACHE_ITEMS, MAX_TEXT_GLYPH_MASK_CACHE_ITEMS,
    MAX_TEXT_IMAGE_CACHE_ITEMS, MIN_TEXT_GLYPH_RUN_CACHE_ITEMS, RETAINED_TEXT_GLYPH_RUN_MIN_QUADS,
    RunAtlasEntries, TEXT_GLYPH_GPU_RUN_IDLE_FRAMES, TEXT_GLYPH_RUN_IDLE_FRAMES, TextGlyphRunDraw,
    TextGlyphRunLookup, TurnedGlyph, ViewportUniformParams, draw_rect_is_visible_in_viewport,
    for_each_visible_glyph,
    glyph_atlas::{GlyphAtlasEntry, TextGlyphAtlas},
    glyph_cut_edges, glyph_rect_aligned, hash_text_draw_for_cache,
    hash_text_raster_geometry_for_cache, log_text_atlas_fallback, sampling_under,
    text_glyph_cache::{
        CachedEmit, CachedGpuTextGlyphRun, CachedTextGlyphRun, CachedTextImage, GlyphEmitOut,
        TextGlyphRunCacheKey, TextImageCacheKey, emit_cached_text_run,
        emit_clipped_or_turned_from_slot, emit_exact_text_hit, record_shared_glyph_cmd,
        text_draw_scissor,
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
    rc_slice_pool::RcSlicePool,
    scene::TextDraw,
};

pub(crate) struct TextResources {
    pub(super) image_cache: BoundedLruCache<TextImageCacheKey, CachedTextImage>,
    pub(super) glyph_atlas: TextGlyphAtlas,
    pub(super) glyph_run_cache: BoundedLruCache<TextGlyphRunCacheKey, CachedTextGlyphRun>,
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
}

impl TextResources {
    pub(super) fn new(glyph_atlas: TextGlyphAtlas, copy_free: UploadMode) -> Self {
        Self {
            image_cache: BoundedLruCache::with_capacity_at_least_one(MAX_TEXT_IMAGE_CACHE_ITEMS),
            glyph_atlas,
            glyph_run_cache: BoundedLruCache::with_capacity_at_least_one(
                MIN_TEXT_GLYPH_RUN_CACHE_ITEMS,
            ),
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
        }
    }

    pub(super) fn record_cache_sizes(&self, stats: &FrameStats) {
        stats.text_pool_size.set(self.image_cache.len() as u32);
        stats
            .text_item_paint_slots
            .set(self.item_cache.paint_slots());
    }

    /// Opens a frame for text runs: runs no frame drew for
    /// [`TEXT_GLYPH_GPU_RUN_IDLE_FRAMES`] leave the GPU cache and those no
    /// frame drew for [`TEXT_GLYPH_RUN_IDLE_FRAMES`] the CPU cache, and the
    /// arena takes back the quads dropped retained runs held.
    pub(super) fn begin_text_glyph_run_frame(&mut self) {
        self.glyph_run_frame += 1;
        let frame = self.glyph_run_frame;
        self.item_cache.begin_frame(self.glyph_atlas.generation());
        let demand = std::mem::take(&mut self.glyph_runs_drawn).saturating_mul(2);
        self.glyph_run_cache.set_cap(
            std::num::NonZeroUsize::new(demand.max(MIN_TEXT_GLYPH_RUN_CACHE_ITEMS))
                .unwrap_or(std::num::NonZeroUsize::MIN),
        );
        evict_idle(
            &mut self.glyph_gpu_run_cache,
            frame,
            (TEXT_GLYPH_GPU_RUN_IDLE_FRAMES, |run| run.last_frame.get()),
            drop,
        );
        let (scratch, entries) = (&mut self.run_glyph_scratch, &mut self.spare_entries);
        evict_idle(
            &mut self.glyph_run_cache,
            frame,
            (TEXT_GLYPH_RUN_IDLE_FRAMES, |run| run.last_frame.get()),
            |run| keep_slices(run, scratch, entries),
        );
        // After a frame that collected no run the texts rest: the slices kept
        // for new runs go with the runs that left.
        if std::mem::take(&mut self.glyph_runs_collected) == 0 {
            self.run_glyph_scratch.clear_spares();
            self.spare_entries.clear();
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
        let raster_rect = text_draw.glyph_reach(raster_rect, text_draw.scale * root_scale);
        match clip {
            Some(clip) if text_draw.text.static_motion() => {
                let device_clip = Rect {
                    x: (clip.x * root_scale).floor(),
                    y: (clip.y * root_scale).floor(),
                    width: ((clip.x + clip.width) * root_scale).ceil()
                        - (clip.x * root_scale).floor(),
                    height: ((clip.y + clip.height) * root_scale).ceil()
                        - (clip.y * root_scale).floor(),
                };
                raster_rect.intersect(device_clip).unwrap_or(raster_rect)
            }
            _ => raster_rect,
        }
    }

    /// The run of `text_draw` from the cache, or collected into
    /// `collected_run` and cached; `None` when the text cannot draw from the
    /// atlas.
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
            return Some(TextGlyphRunLookup {
                glyphs: cached.glyphs.clone(),
                bounds: cached.bounds,
                cached: true,
                entries: (cached.atlas_generation == atlas_generation)
                    .then(|| cached.atlas_entries.as_ref().map(Rc::clone))
                    .flatten(),
            });
        }
        collected_run.clear();
        if collect_solid_text_atlas_run(
            text_draw.raster_request(raster_rect, text_scale),
            &mut self.glyph_mask_cache,
            collected_run,
        )
        .is_none()
        {
            log_text_atlas_fallback(text_draw);
            return None;
        }
        let Some(glyphs) =
            RunGlyphs::of(collected_run.iter().copied(), &mut self.run_glyph_scratch)
        else {
            log_text_atlas_fallback(text_draw);
            return None;
        };
        let bounds = GlyphRunBounds::of(glyphs.iter());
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
                glyphs: glyphs.clone(),
                bounds,
                atlas_entries: None,
                atlas_generation: 0,
                last_frame: Cell::new(frame),
            },
        ) {
            keep_slices(
                evicted,
                &mut self.run_glyph_scratch,
                &mut self.spare_entries,
            );
        }
        Some(TextGlyphRunLookup {
            glyphs,
            bounds,
            cached: false,
            entries: None,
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
        let entry = self
            .glyph_atlas
            .entry(&GlyphAtlasSlotKey::new(glyph.key, glyph.color))?;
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

    /// The atlas entries of a run's drawing glyphs: of `cached_glyph_run`,
    /// which holds only those, or of `collected_run`, retrying once if the
    /// atlas fills and grows mid-run.
    fn prepare_text_glyph_entries(
        &mut self,
        run_key: TextGlyphRunCacheKey,
        cached_glyph_run: Option<&RunGlyphs>,
        collected_run: &[AtlasGlyph],
        entries: &mut Vec<GlyphAtlasEntry>,
        upload: &mut FrameUploads<'_>,
    ) -> Result<Rc<[GlyphAtlasEntry]>, String> {
        for attempt in 0..2 {
            let gen_before = self.glyph_atlas.generation();
            entries.clear();
            let mut seen = RunAtlasEntries::new();
            let mut place = |glyph: &AtlasGlyph| {
                entries.push(seen.entry((&mut *self, &mut *upload), glyph, |t, u| {
                    t.glyph_atlas_entry_for(glyph, u)
                })?);
                Ok(())
            };
            let filled = match cached_glyph_run {
                Some(run) => run.iter().try_for_each(|glyph| place(&glyph)),
                None => collected_run.iter().try_for_each(place),
            };
            match filled {
                Ok(()) => break,
                Err(_) if attempt == 0 && self.glyph_atlas.generation() != gen_before => {
                    self.item_cache.sync_atlas(self.glyph_atlas.generation());
                }
                Err(error) => return Err(error),
            }
        }
        let entries = self.spare_entries.filled(entries);
        if let Some(cached) = self.glyph_run_cache.get_mut(&run_key) {
            cached.atlas_entries = Some(Rc::clone(&entries));
            cached.atlas_generation = self.glyph_atlas.generation();
        }
        Ok(entries)
    }

    fn append_text_glyph_quad_run(
        source_raster_rect: Rect,
        quads: GlyphRunQuads<'_>,
        (clip, cut): (Option<Rect>, Option<[f32; 4]>),
        space: DrawSpace,
        glyph_instances: &mut GlyphInstances,
        hits: Option<&FrameStats>,
    ) -> (GlyphQuads, GlyphExtent, bool) {
        let (viewport, root_scale) = (space.viewport, space.scale);
        let start = glyph_instances.lens();
        let mut extent = GlyphExtent::EMPTY;
        let origin = [source_raster_rect.x, source_raster_rect.y];
        let bounds = quads.bounds.at(origin);
        let mut whole_uncut = false;
        let kind = if viewport.transform.is_identity()
            && cut.is_none_or(|edges| {
                bounds[0] >= edges[0]
                    && bounds[1] >= edges[1]
                    && bounds[2] <= edges[2]
                    && bounds[3] <= edges[3]
            })
            && quads
                .bounds
                .within_viewport(source_raster_rect, clip, viewport, root_scale)
        {
            // Every quad shows whole and uncut: they sit at whole pixels from
            // the run's origin, which then decides their alignment, and
            // their extent is the run's bounds.
            whole_uncut = true;
            glyph_instances.plain.extend(quads.instances_at(origin));
            extent.add(bounds);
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
        (kind, extent, whole_uncut)
    }

    /// The viewport a retained glyph run draws under: its vertices sit at
    /// its raster rect's origin, so an untransformed target moves its offset
    /// back by that origin, and a transformed one adds the origin to each
    /// vertex before its transform, as the shared path's vertices hold it.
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
        (viewport, source_raster_rect): (ViewportUniformParams, Rect),
        scissor: (u32, u32, u32, u32),
        glyph_cmds: &mut Vec<GlyphDrawCmd>,
        upload: &mut FrameUploads<'_>,
    ) -> bool {
        let Some(run) = self.retained_text_glyph_run(cache_key).or_else(|| {
            if self.ensure_retained_text_glyph_run(cache_key, quads, &upload.pipelines.device) {
                self.retained_text_glyph_run(cache_key)
            } else {
                None
            }
        }) else {
            return false;
        };
        let uniform_slot = upload.uniforms.claim_viewport(
            upload.pipelines,
            Self::retained_glyph_viewport(viewport, source_raster_rect),
        );
        upload
            .stats
            .record_text_glyph_atlas_hits(u32::try_from(quads.len()).unwrap_or(u32::MAX));
        // The run's quads sit at whole texels from its raster origin.
        let aligned = viewport.transform.is_identity()
            && glyph_rect_aligned(
                [source_raster_rect.x, source_raster_rect.y, 0.0, 0.0],
                [viewport.offset[0], viewport.offset[1]],
            );
        glyph_cmds.push(GlyphDrawCmd::retained(
            (run, uniform_slot, aligned),
            scissor,
            self.glyph_atlas.bind_group(viewport.transform),
        ));
        true
    }

    /// Appends the glyph atlas draws of `text_draw`, whose logical geometry
    /// `logical` the caller found drawing into a rect `viewport` shows.
    /// `false` when the text cannot draw from the atlas (animated motion, or
    /// a run the atlas cannot hold): nothing was appended, and the caller
    /// draws the text as a rasterized image instead.
    #[inline]
    pub(crate) fn append_text_glyph_draws(
        &mut self,
        (text_draw, logical): (&TextDraw, (Rect, f32)),
        viewport: ViewportUniformParams,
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
                        viewport,
                        root_scale,
                        glyph_instances,
                        glyph_cmds,
                        upload,
                    ),
                }
            }
            TextItemHit::Miss => self.append_text_glyph_draws_miss(
                (text_draw, logical),
                viewport,
                root_scale,
                glyph_instances,
                glyph_cmds,
                upload,
            ),
        }
    }

    #[inline(never)]
    fn append_text_glyph_draws_miss(
        &mut self,
        (text_draw, logical): (&TextDraw, (Rect, f32)),
        viewport: ViewportUniformParams,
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
                    (viewport, root_scale),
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

    /// Appends the draws of a text's run: its retained quads when it has
    /// them, else its visible quads into the frame's shared glyphs. `false`
    /// when the atlas cannot hold its glyphs.
    fn append_text_glyph_run(
        &mut self,
        draw: TextGlyphRunDraw<'_>,
        (viewport, root_scale): (ViewportUniformParams, f32),
        (collected_run, generated_entries): (&[AtlasGlyph], &mut Vec<GlyphAtlasEntry>),
        glyph_instances: &mut GlyphInstances,
        glyph_cmds: &mut Vec<GlyphDrawCmd>,
        upload: &mut FrameUploads<'_>,
    ) -> bool {
        let TextGlyphRunDraw {
            text_draw,
            logical_rect,
            raster_rect,
            run_key,
            run,
        } = draw;
        // The glyphs draw only in their reach, which the text's damage covers.
        let Some(scissor) = text_draw_scissor(text_draw, raster_rect, root_scale, viewport) else {
            return true;
        };
        // A retained run's quads are uploaded whole: under a turn only the
        // shared path cuts them to a clip.
        let clip_needs_cut = !viewport.transform.is_identity() && text_draw.clip.is_some();
        if let Some(entries) = run.entries.as_ref()
            && entries.len() >= RETAINED_TEXT_GLYPH_RUN_MIN_QUADS
            && !clip_needs_cut
            && self.emit_retained_text_glyph_run_if_ready(
                run_key,
                GlyphRunQuads {
                    glyphs: &run.glyphs,
                    entries,
                    texel: self.glyph_atlas.texel(),
                    bounds: run.bounds,
                },
                (viewport, raster_rect),
                scissor,
                glyph_cmds,
                upload,
            )
        {
            return true;
        }

        let (entries, entries_cached) = match run.entries {
            Some(entries) => (entries, true),
            None => {
                let Ok(entries) = self.prepare_text_glyph_entries(
                    run_key,
                    run.cached.then_some(&run.glyphs),
                    collected_run,
                    generated_entries,
                    upload,
                ) else {
                    return false;
                };
                (entries, false)
            }
        };
        let quads = GlyphRunQuads {
            glyphs: &run.glyphs,
            entries: &entries,
            texel: self.glyph_atlas.texel(),
            bounds: run.bounds,
        };
        self.emit_and_cache_shared_run(
            (text_draw, logical_rect, raster_rect, scissor),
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
        let cacheable = quads.len() < RETAINED_TEXT_GLYPH_RUN_MIN_QUADS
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
        let (kind, extent, whole_uncut) = Self::append_text_glyph_quad_run(
            raster_rect,
            quads,
            (text_draw.clip, cut),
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

        let mut cache_key = Self::text_image_cache_key(
            source_draw,
            source_raster_rect,
            text_scale,
            static_text_motion,
        );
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

    fn text_image_cache_key(
        text_draw: &TextDraw,
        raster_rect: Rect,
        text_scale: f32,
        static_text_motion: bool,
    ) -> TextImageCacheKey {
        let mut state = default_hash::new();
        hash_text_draw_for_cache(text_draw, raster_rect, text_scale, &mut state);
        hash_text_raster_geometry_for_cache(raster_rect, static_text_motion, &mut state);
        TextImageCacheKey(state.finish())
    }

    /// The key of a static text's glyph run. A run places its glyphs from
    /// the text's origin and aligns its lines within the text block, so the
    /// size of the rect it draws in does not change it: only an empty rect,
    /// which draws nothing, does.
    fn text_glyph_run_cache_key(
        text_draw: &TextDraw,
        raster_rect: Rect,
        text_scale: f32,
    ) -> TextGlyphRunCacheKey {
        let mut state = default_hash::new();
        hash_text_draw_for_cache(text_draw, raster_rect, text_scale, &mut state);
        (raster_rect.width <= 0.0 || raster_rect.height <= 0.0).hash(&mut state);
        TextGlyphRunCacheKey(state.finish())
    }
}

// Hands `evicted` the entries of `cache` no frame drew for more than
// `idle_frames` before `frame`: the least recently used first, which is the
// order they were last drawn in.
fn evict_idle<K: Clone + Eq + Hash, V>(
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

// Keeps the glyph and atlas entry slices of `run`, which the cache let go
// of, for the next runs of their lengths.
fn keep_slices(
    run: CachedTextGlyphRun,
    scratch: &mut RunGlyphScratch,
    entries: &mut RcSlicePool<GlyphAtlasEntry>,
) {
    run.glyphs.give_back(scratch);
    if let Some(atlas_entries) = run.atlas_entries {
        entries.give(atlas_entries);
    }
}
