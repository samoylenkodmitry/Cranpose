#[cfg(not(target_arch = "wasm32"))]
use std::cell::Cell;
use std::{rc::Weak, sync::Arc};

use cranpose_core::collections::growth_slack::GrowthSlack;
#[cfg(feature = "layer-tree")]
use cranpose_render_common::graph::{LayerNode, RenderNode};
use cranpose_render_common::{
    dev_overlay::{DevOverlayKey, FpsOverlay},
    scene_store::{OverlayLayer, SceneStore},
    text_fonts::TextFonts,
};
use web_time::Instant;

use crate::{
    collect::{
        LayerMotion, RetainedCollect, RetainedSkip, ShownRecord, ShownSink, collect_overlay,
        collect_root,
    },
    fill_budget::FreshFillLimit,
    frame::{
        Damage, DamageRects, DamageRectsPool, ImageContent, OwnedRects, PacketDamage, SharedRects,
    },
    frame_packet::{
        CancelReason, FramePacket, MAX_FRAMES_IN_FLIGHT, PresentOutcome, RenderReturns,
    },
    render::{frame_clear_color, instant_ms, should_log_wgpu_render_stage, timed_stage_start},
    retained_pass::RetainedCatalog,
    scene::Scene,
    scenes::{FrameScenes, LayerIndex, RoomRetention, SceneView, room},
    target_state::{Prediction, ShownWrite, TargetSetting, TargetState},
    window_packets::{PacketDraws, WindowPackets},
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum PacketFor {
    // The window: its frame changes the window's frame before, which the
    // window's target state follows.
    Window,
    // A capture at a scale of its own, drawn whole.
    Capture,
}

/// The producer side of a frame: owns the scene graph and the fonts the app
/// lays its text out with, and collects each frame into the packet the
/// present stage draws.
pub(crate) struct RendererFrontend {
    pub(crate) scene: Scene,
    pub(crate) text_fonts: TextFonts,
    pub(crate) app_context: Option<Weak<cranpose_ui::AppContext>>,
    pub(crate) root_scale: f32,
    pub(crate) dev_overlay_cache: Option<DevOverlayKey>,
    // The overlays' records; empty while no overlay shows.
    pub(crate) dev_overlay: SceneStore,
    pub(crate) fps_overlay: Option<FpsOverlay>,
    pub(crate) inspector_overlay: Option<OverlayLayer>,
    describe_dev_overlay: Option<fn(&mut Self)>,
    // The scenes of packets that came back, cleared, for the next packets
    // to write: the scene returned last goes out first.
    spare_scenes: Vec<FrameScenes>,
    // How a culled window walk of the root drew each record, which its target
    // reads as the walk ends: the list stays here, as no packet in flight
    // needs it, and remains empty on unculled walks that write directly.
    root_shown: Vec<ShownRecord>,
    root_shown_retention: RoomRetention,
    pub(crate) layer_motion: LayerMotion,
    pub(crate) frame_sequence: u64,
    pub(crate) transparent_background: bool,
    // Whether the app held still since the last packet; the next one says so.
    pub(crate) held_still: bool,
    // Whether a pointer is held for the next packet's frame.
    pub(crate) pointer_held: bool,
    pub(crate) fresh_fill_limit: Option<FreshFillLimit>,
    pub(crate) memory_budget: crate::GpuMemoryBudget,
    // The packet a surface did not show yet, kept by `keep_packet` for the
    // frame drawn next.
    kept_packet: Option<FramePacket>,
    // What the window drew of each record of the scene and of the overlays,
    // which each window frame's damage is worked out against.
    target: TargetState,
    overlay_target: TargetState,
    // The window packets built last, which a window walk culls against.
    window: WindowPackets,
    // Recycled `Arc<DamageRects>` buffers shared across packets and histories.
    damage_pool: DamageRectsPool,
    // Reusable scratch for predicted damage when a change escapes `begun`.
    predict_scratch: DamageRects,
    // Whether the next window walk takes every record: an image refused a
    // culled packet.
    uncull_next: bool,
    // The surface epoch of the window packet built last: the images of a
    // newer surface hold no frame the window drew.
    surface_epoch: u64,
    // Whether the last window walk that took every record found a backdrop,
    // whose reads a culled walk does not follow.
    backdrops: bool,
    // The renderer's count of pipeline landings as the next packet is built:
    // a frame draws the stand-ins of the frame its target holds again only
    // once the count moved. `None` while no renderer counts them.
    pub(crate) landings: Option<u64>,
    retained_catalog: RetainedCatalog,
    recompile_retained_next: bool,
    retained_ready: bool,
    pub(crate) unmounted_nodes: Vec<cranpose_core::NodeId>,
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) pending_background_work: Cell<bool>,
}

#[derive(Clone, Copy)]
enum RootShownMode {
    None,
    Direct,
    Buffered,
}

impl RendererFrontend {
    pub(crate) fn reset_retained(
        &mut self,
        compilation: crate::pipeline_compiler::PipelineCompilation,
    ) {
        self.retained_catalog.clear();
        self.recompile_retained_next = false;
        self.retained_ready = compilation == crate::pipeline_compiler::PipelineCompilation::Inline;
        #[cfg(not(target_arch = "wasm32"))]
        self.pending_background_work.set(false);
    }
    // Draws the layers that lie over the scene, after a call set one. Only
    // these calls name the function that writes the layers' records, so an
    // app that sets no layer carries none of its code.
    pub(crate) fn show_dev_overlay(&mut self) {
        self.describe_dev_overlay = Some(Self::describe_layers);
        self.refresh_dev_overlay();
    }

    fn refresh_dev_overlay(&mut self) {
        self.recycle_kept_packet();
        let layered = self.fps_overlay.is_some() || self.inspector_overlay.is_some();
        match self.describe_dev_overlay {
            Some(describe) if layered => describe(self),
            _ => self.dev_overlay.clear(),
        }
    }

    fn describe_layers(&mut self) {
        let window = self
            .fps_overlay
            .as_ref()
            .map_or_else(Default::default, |fps| fps.window);
        // The inspector draws over the frame counter, as the last layer of
        // the overlay's root.
        let layers = self
            .fps_overlay
            .iter()
            .map(|fps| &fps.layer)
            .chain(&self.inspector_overlay);
        self.dev_overlay.describe_overlay(window, layers);
    }

    // Replaces the overlay with the records of `overlay`, a layer tree, in a
    // root of its own.
    #[cfg(feature = "layer-tree")]
    pub(crate) fn describe_overlay_tree(&mut self, overlay: Option<LayerNode>) {
        self.recycle_kept_packet();
        match overlay {
            Some(layer) => self.dev_overlay.describe(&LayerNode {
                children: vec![RenderNode::Layer(Box::new(layer))],
                ..Default::default()
            }),
            None => self.dev_overlay.clear(),
        }
    }

    fn recycle_kept_packet(&mut self) {
        if let Some(packet) = self.kept_packet.take() {
            self.recycle(packet);
        }
    }

    pub(crate) fn clear_fps_overlay(&mut self) {
        self.fps_overlay = None;
        self.dev_overlay_cache = None;
        self.refresh_dev_overlay();
    }
    pub(crate) fn new(text_fonts: TextFonts) -> Self {
        let mut scene = Scene::new();
        scene.track_released_layers();
        Self {
            scene,
            text_fonts,
            app_context: None,
            root_scale: 1.0,
            dev_overlay_cache: None,
            dev_overlay: SceneStore::new(),
            fps_overlay: None,
            inspector_overlay: None,
            describe_dev_overlay: None,
            spare_scenes: Vec::with_capacity(MAX_FRAMES_IN_FLIGHT),
            root_shown: Vec::new(),
            root_shown_retention: RoomRetention::default(),
            layer_motion: LayerMotion::default(),
            frame_sequence: 0,
            transparent_background: false,
            held_still: false,
            pointer_held: false,
            fresh_fill_limit: None,
            memory_budget: crate::GpuMemoryBudget::default(),
            kept_packet: None,
            target: TargetState::default(),
            overlay_target: TargetState::default(),
            window: WindowPackets::default(),
            damage_pool: DamageRectsPool::producer(),
            predict_scratch: DamageRects::default(),
            uncull_next: false,
            surface_epoch: 0,
            backdrops: false,
            landings: None,
            retained_catalog: RetainedCatalog::default(),
            recompile_retained_next: false,
            retained_ready: true,
            unmounted_nodes: Vec::new(),
            #[cfg(not(target_arch = "wasm32"))]
            pending_background_work: Cell::new(false),
        }
    }

    pub(crate) fn build_frame_packet(
        &mut self,
        width: u32,
        height: u32,
        renderer_epoch: u64,
        surface_epoch: u64,
    ) -> Option<FramePacket> {
        self.build_frame_packet_with_scale(
            (width, height, self.root_scale),
            renderer_epoch,
            surface_epoch,
            PacketFor::Window,
        )
    }

    pub(crate) fn build_frame_packet_with_scale(
        &mut self,
        (width, height, root_scale): (u32, u32, f32),
        renderer_epoch: u64,
        surface_epoch: u64,
        purpose: PacketFor,
    ) -> Option<FramePacket> {
        self.scene.root_layer()?;
        let app_context = self.app_context.as_ref().and_then(Weak::upgrade);
        match app_context {
            Some(app_context) => app_context.enter(|| {
                self.build_frame_packet_inner(
                    (width, height, root_scale),
                    renderer_epoch,
                    surface_epoch,
                    purpose,
                )
            }),
            None => self.build_frame_packet_inner(
                (width, height, root_scale),
                renderer_epoch,
                surface_epoch,
                purpose,
            ),
        }
    }

    fn build_frame_packet_inner(
        &mut self,
        (width, height, root_scale): (u32, u32, f32),
        renderer_epoch: u64,
        surface_epoch: u64,
        purpose: PacketFor,
    ) -> Option<FramePacket> {
        let build_start = timed_stage_start();
        let window = purpose == PacketFor::Window;
        let debug_toggles = cranpose_core::debug_toggles::debug_toggle_generation();
        if window {
            if surface_epoch != self.surface_epoch {
                self.surface_epoch = surface_epoch;
                self.window.hold(None, &mut self.damage_pool);
            }
            self.begin_targets(TargetSetting {
                viewport: (width, height),
                root_scale,
                clear: frame_clear_color(self.transparent_background),
                debug_toggles,
            });
        }
        self.scene.root_layer()?;
        let mut scenes = self.spare_scenes.pop().unwrap_or_default();
        // The region starts from the areas the targets drew the changed
        // records in, which their ends add the new areas to.
        let mut cull = if window {
            self.take_cull_region()
        } else {
            None
        };
        let mut overlay_damage = Damage::Full;
        let overlay = self.collect_overlays(root_scale, purpose, &mut overlay_damage, &mut scenes);
        let mut damage = PacketDamage::WHOLE;
        let root = self.collect_scene(
            (width, height, root_scale),
            purpose,
            (overlay, &overlay_damage),
            (&mut damage, &mut cull),
            &mut scenes,
        );
        self.damage_pool.give_damage(overlay_damage);
        let after_root_collect = build_start.map(|_| Instant::now());
        self.frame_sequence = self.frame_sequence.wrapping_add(1);
        let scene_update = self.scene.store().version();
        let draws = PacketDraws {
            scene: scene_update,
            overlay: self.dev_overlay.version(),
            viewport: (width, height),
            root_scale: root_scale.to_bits(),
            transparent: self.transparent_background,
        };
        if window {
            self.window_packet_damage(&mut damage, draws);
        } else {
            self.damage_pool.give_packet(damage);
            damage = self.window.capture_damage(draws);
        }
        let culled = cull.map(|region| {
            if region.is_empty() {
                self.damage_pool.give(region);
                SharedRects::EMPTY
            } else {
                SharedRects::from_arc(region)
            }
        });
        let packet = FramePacket {
            frame_id: self.frame_sequence,
            viewport: (width, height),
            renderer_epoch,
            surface_epoch,
            root_scale,
            scenes,
            root,
            overlay,
            transparent_background: self.transparent_background,
            debug_toggles,
            pointer_held: std::mem::take(&mut self.pointer_held),
            fresh_fill_limit: self.fresh_fill_limit,
            memory_budget: self.memory_budget,
            scene_update,
            damage,
            skipped: window && !self.target.records(),
            culled_landings: culled.as_ref().and(self.landings),
            culled,
        };
        if let (Some(build_start), Some(after_root_collect)) = (build_start, after_root_collect) {
            let after_build = Instant::now();
            if let Some(total_ms) = should_log_wgpu_render_stage(build_start, after_build) {
                log::warn!(
                    "[wgpu-render-stage:frontend-collect] total_ms={total_ms:.2} collect_ms={:.2}",
                    instant_ms(build_start, after_root_collect),
                );
            }
        }
        Some(packet)
    }

    fn take_cull_region(&mut self) -> Option<Arc<OwnedRects>> {
        let mut region = self.damage_pool.take();
        if self.cull_region(
            Arc::get_mut(&mut region)
                .expect("cull buffer is uniquely owned")
                .rects_mut(),
        ) {
            Some(region)
        } else {
            self.damage_pool.give(region);
            None
        }
    }

    // The overlays' scene for a frame at `root_scale` for `purpose`; writes
    // into `damage` what a window frame changes of them.
    fn collect_overlays(
        &mut self,
        root_scale: f32,
        purpose: PacketFor,
        damage: &mut Damage,
        scenes: &mut FrameScenes,
    ) -> Option<LayerIndex> {
        let window = purpose == PacketFor::Window;
        let records = window && self.overlay_target.records();
        let overlay = self.dev_overlay.root_layer().map(|overlay| {
            let mut shown = records
                .then(|| ShownSink::Direct(self.overlay_target.direct_writer(&self.dev_overlay)));
            collect_overlay(overlay, root_scale, shown.as_mut(), scenes)
        });
        if window {
            let write = if records && overlay.is_some() {
                ShownWrite::Direct
            } else {
                ShownWrite::None
            };
            self.overlay_target.end(
                &self.dev_overlay,
                overlay.map(|overlay| scenes.view(overlay)),
                write,
                damage,
                &mut self.damage_pool,
            );
        } else {
            self.damage_pool
                .give_damage(std::mem::replace(damage, Damage::Full));
        }
        overlay
    }

    fn root_shown_mode(&self, purpose: PacketFor, cull: Option<&OwnedRects>) -> RootShownMode {
        if purpose != PacketFor::Window || !self.target.needs_shown() {
            RootShownMode::None
        } else if cull.is_some() {
            RootShownMode::Buffered
        } else {
            RootShownMode::Direct
        }
    }

    fn finish_root_collect(
        &mut self,
        view: SceneView<'_>,
        mode: RootShownMode,
        damage: &mut Damage,
    ) {
        let store = self.scene.store();
        let write = match mode {
            RootShownMode::None => ShownWrite::None,
            RootShownMode::Direct => ShownWrite::Direct,
            RootShownMode::Buffered => ShownWrite::Buffered(&self.root_shown),
        };
        self.target
            .end(store, Some(view), write, damage, &mut self.damage_pool);
        if matches!(mode, RootShownMode::Buffered) {
            self.trim_root_shown();
        }
    }

    // The scene's root scene for a frame of `viewport` at `root_scale` for
    // `purpose`, over `overlay` that changes `overlay_damage`. Writes into
    // `damage` what a window frame changes against the packet before. A
    // window walk culls the root to `cull`, which the frame widens by what
    // the next image repaints, or drops. A culled walk an image repaints
    // past is taken again over what it repaints once, and then over every
    // record.
    fn collect_scene(
        &mut self,
        (width, height, root_scale): (u32, u32, f32),
        purpose: PacketFor,
        (overlay, overlay_damage): (Option<LayerIndex>, &Damage),
        (damage, cull): (&mut PacketDamage, &mut Option<Arc<OwnedRects>>),
        scenes: &mut FrameScenes,
    ) -> LayerIndex {
        let window = purpose == PacketFor::Window;
        let viewport = (width, height);
        damage.since = self.since();
        let next = self.frame_sequence.wrapping_add(1);
        if let Some(region) = cull.as_mut()
            && !self.widen_by_predicted_repaint(
                Arc::get_mut(region)
                    .expect("cull buffer is uniquely owned")
                    .rects_mut(),
                next,
                damage.since,
                overlay_damage,
                viewport,
            )
        {
            Self::drop_cull(&mut self.damage_pool, cull);
        }
        let overlay_backdrops =
            overlay.is_some_and(|overlay| scenes.view(overlay).contains_backdrop());
        // Only the first walk of a window frame whose target needs updated
        // `Shown` entries records how it draws each record; a culled walk
        // buffers into `root_shown`, while a full walk writes directly.
        let mut shown_mode = self.root_shown_mode(purpose, cull.as_deref());
        let allow_skip = if std::mem::take(&mut self.recompile_retained_next) {
            RetainedSkip::Recompile
        } else {
            RetainedSkip::Allow
        };
        // Whether a walk of the frame ran before this one.
        let mut again = false;
        let mut repaint = DamageRects::default();
        // A culled walk may be taken again over what the first one wrote.
        if cull.is_some() {
            scenes.save();
        }
        let root = loop {
            let root = self.walk_root_layer(
                (viewport, root_scale),
                (window, shown_mode, allow_skip),
                cull.as_deref(),
                scenes,
            );
            if !window {
                break root;
            }
            let view = scenes.view(root);
            if !again {
                self.finish_root_collect(view, shown_mode, &mut damage.damage);
                damage
                    .damage
                    .add(overlay_damage, viewport, &mut self.damage_pool);
            } else if view.contains_backdrop() {
                self.target
                    .end_again(view, &mut damage.damage, &mut self.damage_pool);
                damage
                    .damage
                    .add(overlay_damage, viewport, &mut self.damage_pool);
            }
            let Some(region) = cull.as_mut() else {
                break root;
            };
            let repainted = !(overlay_backdrops || view.contains_backdrop())
                && self.window.repaint(
                    next,
                    damage,
                    viewport,
                    self.landings,
                    &mut repaint,
                    &mut self.damage_pool,
                );
            if repainted && region.covers(&repaint) {
                break root;
            }
            scenes.restore();
            if repainted && !again {
                Self::grow_cull(region, &repaint);
            } else {
                Self::drop_cull(&mut self.damage_pool, cull);
            }
            again = true;
            shown_mode = RootShownMode::None;
        };
        if cull.is_none() {
            self.backdrops = window && (overlay_backdrops || scenes.view(root).contains_backdrop());
        }
        root
    }

    fn trim_root_shown(&mut self) {
        const ROOT_SHOWN_SETTLE_FRAMES: u8 = 30;
        const ROOT_SHOWN_FLOOR_BYTES: usize = 128 * 1024;
        if self.root_shown_retention.settle_floor(
            room(&self.root_shown),
            ROOT_SHOWN_SETTLE_FRAMES,
            ROOT_SHOWN_FLOOR_BYTES,
        ) {
            let floor_len = ROOT_SHOWN_FLOOR_BYTES / size_of::<ShownRecord>();
            let target = self
                .root_shown
                .len()
                .saturating_add(self.root_shown.len() / 4)
                .max(floor_len);
            self.root_shown.shrink_to(target);
        }
        self.root_shown.clear();
    }

    fn walk_root_layer(
        &mut self,
        (viewport, root_scale): ((u32, u32), f32),
        (window, shown_mode, allow_skip): (bool, RootShownMode, RetainedSkip),
        cull: Option<&OwnedRects>,
        scenes: &mut FrameScenes,
    ) -> LayerIndex {
        let store = self.scene.store();
        let root_layer = store.root_layer().expect("the scene has a root");
        match cull {
            Some(region) => {
                let setting = self.target.current_setting();
                let culled = self.target.cull(store, region);
                self.root_shown.clear();
                let mut shown = matches!(shown_mode, RootShownMode::Buffered)
                    .then(|| ShownSink::Buffered(&mut self.root_shown));
                #[cfg(not(target_arch = "wasm32"))]
                let retained = (window && self.retained_ready).then_some(RetainedCollect {
                    catalog: &self.retained_catalog,
                    shown: None,
                    viewport,
                    root_scale,
                    setting,
                    allow_skip,
                });
                #[cfg(target_arch = "wasm32")]
                let retained = None;
                collect_root(
                    root_layer,
                    (store.update(), shown.as_mut()),
                    (Some(&culled), retained),
                    &mut self.layer_motion,
                    root_scale,
                    scenes,
                )
            }
            None => {
                let setting = self.target.current_setting();
                let (validity, mut shown) = match shown_mode {
                    RootShownMode::Direct => {
                        let (validity, writer) = self.target.direct_walk_parts(store);
                        (validity, Some(ShownSink::Direct(writer)))
                    }
                    RootShownMode::Buffered | RootShownMode::None => {
                        (self.target.shown_validity(), None)
                    }
                };
                let retained = (window && self.retained_ready).then_some(RetainedCollect {
                    catalog: &self.retained_catalog,
                    shown: Some(validity),
                    viewport,
                    root_scale,
                    setting,
                    allow_skip,
                });
                collect_root(
                    root_layer,
                    (store.update(), shown.as_mut()),
                    (None, retained),
                    &mut self.layer_motion,
                    root_scale,
                    scenes,
                )
            }
        }
    }

    fn grow_cull(region: &mut Arc<OwnedRects>, repaint: &DamageRects) {
        Arc::get_mut(region)
            .expect("cull buffer is uniquely owned")
            .rects_mut()
            .add_all(repaint);
    }

    fn drop_cull(pool: &mut DamageRectsPool, cull: &mut Option<Arc<OwnedRects>>) {
        if let Some(dropped) = cull.take() {
            pool.give(dropped);
        }
    }

    // Widens `region`, which a window walk culls to, by what the next image
    // repaints when the frame changes what the target predicts, so the walk
    // takes in the repaint without walking again; `false`, a walk of every
    // record, when the frame changes most of the window or that image
    // repaints whole. Out of line: a window's first frame culls nothing.
    #[inline(never)]
    fn widen_by_predicted_repaint(
        &mut self,
        region: &mut DamageRects,
        next: u64,
        since: Option<u64>,
        overlay_damage: &Damage,
        viewport: (u32, u32),
    ) -> bool {
        let prediction = self
            .target
            .predict_damage(self.scene.store(), &mut self.predict_scratch);
        let predicted_in_scratch = match prediction {
            Prediction::Unknown => return true,
            Prediction::Whole => return false,
            Prediction::Begun => false,
            Prediction::Scratch => true,
        };
        let mut repaint = DamageRects::default();
        let repainted = match overlay_damage {
            Damage::Full | Damage::Skipped => return false,
            Damage::Part(more) if more.is_empty() => {
                let part = if predicted_in_scratch {
                    &self.predict_scratch
                } else {
                    self.target.begun().expect("begun holds predicted areas")
                };
                let head = crate::frame::HeadDamage {
                    frame: next,
                    since,
                    part,
                };
                self.window.repaint_rects(
                    &head,
                    viewport,
                    self.landings,
                    &mut repaint,
                    &mut self.damage_pool,
                )
            }
            Damage::Part(more) => {
                if !predicted_in_scratch && let Some(begun) = self.target.begun() {
                    self.predict_scratch.assign(begun);
                }
                if let Some(more) = more.as_rects() {
                    self.predict_scratch.add_all(more);
                }
                let limit = crate::frame::FULL_SHARE * (viewport.0 as f32) * (viewport.1 as f32);
                if self.predict_scratch.pixels() > limit {
                    return false;
                }
                let head = crate::frame::HeadDamage {
                    frame: next,
                    since,
                    part: &self.predict_scratch,
                };
                self.window.repaint_rects(
                    &head,
                    viewport,
                    self.landings,
                    &mut repaint,
                    &mut self.damage_pool,
                )
            }
        };
        if !repainted {
            return false;
        }
        region.add_all(&repaint);
        true
    }

    // Gives back at rest the room the kept scenes took, the room of the
    // records the last walk showed, which the next walk lends again cleared,
    // and the overlays' records past what they hold.
    pub(crate) fn trim(&mut self) {
        for scenes in &mut self.spare_scenes {
            scenes.trim();
        }
        self.root_shown.clear();
        self.root_shown.trim_growth_slack();
        self.dev_overlay.trim();
    }

    // Starts a window frame of `setting` in the targets of the scene and of
    // the overlays.
    fn begin_targets(&mut self, setting: TargetSetting) {
        if std::mem::take(&mut self.held_still) {
            self.target.held_still();
        }
        self.target
            .begin(self.scene.store(), setting, &mut self.damage_pool);
        self.scene.follow(self.target.followed());
        self.overlay_target
            .begin(&self.dev_overlay, setting, &mut self.damage_pool);
        self.dev_overlay.follow(self.overlay_target.followed());
        if self.target.records() {
            self.scene.refresh_reach();
        }
        if self.overlay_target.records() {
            self.dev_overlay.refresh_reach();
        }
    }

    // Writes into `region` the region a window walk may cull to: the damages
    // since the oldest packet the window's targets hold, and the areas the
    // targets drew the changed records in; `false` when the walk takes every
    // record.
    fn cull_region(&mut self, region: &mut DamageRects) -> bool {
        if std::mem::take(&mut self.uncull_next) || self.backdrops {
            return false;
        }
        let (Some(target), Some(overlay)) = (self.target.begun(), self.overlay_target.begun())
        else {
            return false;
        };
        self.window
            .cull_region([target, overlay], self.landings, region)
    }

    // The last window packet, when the targets knew what the images held
    // before this frame: the packet the next one changes against.
    fn since(&self) -> Option<u64> {
        self.window
            .last()
            .filter(|_| self.target.knew_before() && self.overlay_target.knew_before())
    }

    // Makes `damage`, what the frame changes, the damage of the window
    // packet that draws `draws`, and notes the packet built.
    fn window_packet_damage(&mut self, damage: &mut PacketDamage, draws: PacketDraws) {
        damage.since = self.since();
        self.window
            .carry(damage, draws.viewport, &mut self.damage_pool);
        self.window
            .built(self.frame_sequence, damage, draws, &mut self.damage_pool);
    }

    // Takes the window packet at `width` by `height` and draws it with
    // `draw` into `image`; a packet an image refused as culled past what it
    // needs is built again with every draw and drawn again, as is one for a
    // texture that keeps no frame. `None` when the scene has no root.
    pub(crate) fn draw_window(
        &mut self,
        (width, height): (u32, u32),
        (renderer_epoch, surface_epoch): (u64, u64),
        image: ImageContent,
        mut draw: impl FnMut(FramePacket, &mut RenderReturns) -> Result<(), String>,
    ) -> Option<Result<PresentOutcome, String>> {
        self.uncull_next |= image == ImageContent::Untracked;
        loop {
            let packet = self.take_packet(width, height, renderer_epoch, surface_epoch)?;
            let mut returns = RenderReturns::default();
            let result = draw(packet, &mut returns);
            let outcome = returns.outcome;
            let refused = outcome == PresentOutcome::Cancelled(CancelReason::NeedsWhole);
            self.apply_returns(returns);
            if !refused {
                return Some(result.map(|()| outcome));
            }
        }
    }

    // The window packet of the current scene at `width` by `height`: the one
    // kept by `keep_packet` while the scene and the frame's setting stay as
    // they were, else a new one.
    pub(crate) fn take_packet(
        &mut self,
        width: u32,
        height: u32,
        renderer_epoch: u64,
        surface_epoch: u64,
    ) -> Option<FramePacket> {
        self.scene.root_layer()?;
        let version = self.scene.store().version();
        if let Some(packet) = self.kept_packet.take() {
            if packet.scene_update == version
                && packet.viewport == (width, height)
                && (packet.renderer_epoch, packet.surface_epoch) == (renderer_epoch, surface_epoch)
                && packet.root_scale.to_bits() == self.root_scale.to_bits()
                && packet.transparent_background == self.transparent_background
            {
                return Some(packet);
            }
            self.recycle(packet);
        }
        self.build_frame_packet(width, height, renderer_epoch, surface_epoch)
    }

    // Keeps `packet`, which no surface showed yet, for the next `take_packet`.
    pub(crate) fn keep_packet(&mut self, packet: FramePacket) {
        self.kept_packet = Some(packet);
    }

    // Completes a `shows_scene` check: returns any displaced damage buffer,
    // then recycles `packet` when shown or keeps it for the draw that follows.
    pub(crate) fn finish_shows(
        &mut self,
        packet: FramePacket,
        outcome: crate::render::ShowsResult,
    ) -> bool {
        match outcome {
            crate::render::ShowsResult::Shown(displaced) => {
                if let Some(buf) = displaced {
                    self.damage_pool.give(buf);
                }
                self.recycle(packet);
                true
            }
            crate::render::ShowsResult::Changed(displaced) => {
                if let Some(buf) = displaced {
                    self.damage_pool.give(buf);
                }
                self.keep_packet(packet);
                false
            }
        }
    }

    // Takes back the scenes of a packet nothing drew. The next window
    // packet changes against what the packet changed against.
    pub(crate) fn recycle(&mut self, packet: FramePacket) {
        self.window
            .went_back(packet.frame_id, packet.damage, &mut self.damage_pool);
        let recycled_culled = packet.culled.and_then(SharedRects::into_arc);
        self.apply_returns(RenderReturns {
            scene: Some(packet.scenes),
            recycled_culled,
            ..RenderReturns::default()
        });
    }

    // Forgets the frames the window's targets hold: the renderer let a
    // target's frame go.
    pub(crate) fn forget_held(&mut self) {
        self.window.hold(None, &mut self.damage_pool);
    }

    pub(crate) fn fill_cpu_allocation_stats(&self, stats: &mut crate::DebugCpuAllocationStats) {
        stats.scene_graph_node_count = self.scene.store().node_count();
        stats.scene_graph_heap_bytes = self.scene.store().heap_bytes();
        stats.frame_scenes_bytes = self
            .spare_scenes
            .iter()
            .map(FrameScenes::heap_bytes)
            .sum::<usize>()
            + self.root_shown.capacity() * size_of::<ShownRecord>();
        stats.frame_scenes_built = crate::scenes::frame_scenes_built();
        stats.scene_hits = self.scene.hit_storage();
        stats.producer_damage_allocations = self.damage_pool.allocations();
        stats.retained_metadata_bytes = self.target.retained_metadata_bytes()
            + self.overlay_target.retained_metadata_bytes()
            + self.retained_catalog.heap_bytes();
    }

    // Takes back the buffers and the scenes of a warm frame, drawn by a
    // renderer that takes the window next: what that renderer holds and
    // compiled tells nothing of the renderer that draws the window now.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn apply_warm_returns(&mut self, returns: RenderReturns) {
        self.apply_returns(RenderReturns {
            held: returns.held,
            recycled_damage: returns.recycled_damage,
            recycled_culled: returns.recycled_culled,
            scene: returns.scene,
            ..RenderReturns::default()
        });
    }

    pub(crate) fn apply_returns(&mut self, returns: RenderReturns) {
        if let Some(drawn) = returns.target {
            self.target.drawn(drawn);
            self.window.hold(returns.held, &mut self.damage_pool);
        } else if let Some(held) = returns.held {
            self.damage_pool.give_damage(held.stand_ins);
        }
        if let Some(buf) = returns.recycled_damage {
            self.damage_pool.give(buf);
        }
        if let Some(buf) = returns.recycled_culled {
            self.damage_pool.give(buf);
        }
        if let Some(update) = returns.retained_catalog {
            self.retained_catalog.apply(update);
        }
        if returns.retained_recompile {
            self.recompile_retained_next = true;
        }
        if let Some(ready) = returns.retained_ready {
            self.retained_ready = ready;
        }
        #[cfg(not(target_arch = "wasm32"))]
        if returns.needs_background_start {
            self.pending_background_work.set(true);
        }
        if returns.outcome == PresentOutcome::Cancelled(CancelReason::NeedsWhole) {
            self.uncull_next = true;
        }
        if let Some(mut scenes) = returns.scene
            && self.spare_scenes.len() < MAX_FRAMES_IN_FLIGHT
        {
            scenes.clear();
            self.spare_scenes.push(scenes);
        }
    }
}

#[cfg(test)]
#[path = "tests/frontend_tests.rs"]
mod tests;
