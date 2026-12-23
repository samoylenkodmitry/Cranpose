// What a frame changes against the frame its target kept, and what it draws
// for that.

use std::{rc::Rc, sync::Arc};

use super::{FrameOutput, FrameRoot, GpuRenderer, OutputMode, surface_is_direct_root};
use crate::{
    frame::{
        ClearedImages, Damage, DamageRects, DamageRectsPool, FrameDamages, FrameWindow, Held,
        ImageContent, OwnSake, OwnedRects, PresentedImage, Repaint, Since, StandInPixels,
        SwapchainHistory, keeps_copy, whole_when_lighter,
    },
    frame_packet::{CancelReason, FramePacket, HeldWindow, RenderReturns},
    gpu_stats::{FrameDamage, FrameStats},
    offscreen::OffscreenTarget,
    target_state::{DrawnKind, TargetDrawn},
};

// Render-side damage history, swapchain history, cleared-image copy state, and
// render-owned buffer pool. Producer buffers enter only through `frame_damages`
// and return to the producer via `RenderReturns`; render-side unions allocate
// from and recycle back to `pool`.
pub(crate) struct PresentDamage {
    pub(crate) frame_damages: FrameDamages,
    pub(crate) pool: DamageRectsPool,
    pub(crate) swapchain: SwapchainHistory,
    pub(crate) cleared: ClearedImages,
    pub(crate) shows_scratch: DamageRects,
}

impl Default for PresentDamage {
    fn default() -> Self {
        Self {
            frame_damages: FrameDamages::default(),
            pool: DamageRectsPool::render(),
            swapchain: SwapchainHistory::default(),
            cleared: ClearedImages::default(),
            shows_scratch: DamageRects::default(),
        }
    }
}

impl PresentDamage {
    // Keeps what `packet`, of a window of `viewport`, changes, for the targets
    // that hold an earlier frame. Returns a uniquely owned displaced producer
    // buffer for `RenderReturns` when one falls off the history.
    pub(crate) fn note_damage(
        &mut self,
        packet: &FramePacket,
        viewport: (u32, u32),
    ) -> Option<Arc<OwnedRects>> {
        let displaced = self.frame_damages.note(packet.frame_id, &packet.damage);
        self.swapchain.fold(
            packet.frame_id,
            &packet.damage,
            viewport,
            &self.frame_damages,
            &mut self.pool,
        );
        displaced.and_then(|old| old.damage.into_unique_producer_arc())
    }

    // Whether `packet` draws what the surface shows, plus any displaced
    // producer buffer that must be returned to the producer's pool.
    pub(crate) fn shows(
        &mut self,
        packet: &FramePacket,
        viewport: (u32, u32),
        setting: u64,
        landings: u64,
    ) -> (bool, Option<Arc<OwnedRects>>) {
        let displaced = self.note_damage(packet, viewport);
        let frame = FrameWindow {
            packet,
            viewport,
            setting,
            landings,
        };
        let shown = self
            .swapchain
            .shows(&frame, &self.frame_damages, &mut self.shows_scratch);
        (shown, displaced)
    }

    // What `frame`, drawn straight into `image`, changes there: over the frame
    // a swapchain image holds, or whole into an image whose pixels the
    // renderer does not know, which the composition target may keep a copy of
    // for the images that follow.
    pub(super) fn straight_damage(
        &mut self,
        frame: &FrameWindow<'_>,
        image: ImageContent,
    ) -> Option<FrameDamagePlan> {
        let held = frame.held();
        let (since, keeping, image) = match image {
            ImageContent::Untracked => return None,
            ImageContent::Numbered(image) => {
                // The frame changes what the frame presented last showed by
                // its damage; it draws over what its image holds by the
                // damages since that image's frame.
                let damage =
                    self.swapchain
                        .presented_damage(frame, &self.frame_damages, &mut self.pool);
                // A texture drawn into frame after frame is the only image:
                // no other one ever needs a copy of the frame.
                let alone = image.images == 1;
                if alone
                    || !(self.swapchain.holds_none(image) && self.swapchain.may_hand_out_unknown())
                {
                    let over = self.swapchain.changed_since(
                        image,
                        frame,
                        &self.frame_damages,
                        &mut self.pool,
                    );
                    if alone || !catches_up(&over, frame) {
                        return Some(
                            FrameDamagePlan::new(damage, Keeper::Image(image), held)
                                .over(over, &mut self.pool),
                        );
                    }
                    // The frame draws the whole window over stand-ins once
                    // a pipeline landed: the composition target keeps it,
                    // and the images that hold a frame from before it take
                    // the copy.
                    self.pool.give_damage(over.damage);
                    self.pool.give_damage(over.stand_ins);
                    self.cleared.catch_up_from = Some(frame.packet.frame_id);
                    let keeper = Keeper::Cleared {
                        keeping: true,
                        image: Some(image),
                    };
                    return Some(FrameDamagePlan::new(damage, keeper, held).whole(&mut self.pool));
                }
                // An image that comes without a frame while more such images
                // may follow takes the frame whole.
                let lighter = whole_when_lighter(damage.clone(), frame, &mut self.pool);
                let keeping = keeps_copy(&lighter, frame);
                self.cleared.catch_up_from =
                    catches_up(&lighter, frame).then_some(frame.packet.frame_id);
                self.pool.give_damage(lighter.damage);
                self.pool.give_damage(lighter.stand_ins);
                (damage, keeping, Some(image))
            }
            ImageContent::Cleared => {
                let (damage, keeping) =
                    self.cleared
                        .damage(&self.frame_damages, frame, &mut self.pool);
                (damage, keeping, None)
            }
        };
        let keeper = Keeper::Cleared { keeping, image };
        Some(FrameDamagePlan::new(since, keeper, held).whole(&mut self.pool))
    }
}

// Whether the composition target keeps a copy of `frame`, which draws a page
// that costs more drawn whole than copied whole over stand-ins once a
// pipeline landed, for the swapchain images that hold a frame from before
// it: each such image would otherwise draw the whole window again.
fn catches_up(since: &Since, frame: &FrameWindow<'_>) -> bool {
    since.own_sake == Some(OwnSake::StandIns) && keeps_copy(since, frame)
}

// The targets a window frame keeps its pixels in.
pub(super) struct Keepers<'a> {
    // The frame the composition target holds, when the renderer has one.
    pub(super) composition: Option<&'a mut Option<Held>>,
    pub(super) swapchain: &'a mut SwapchainHistory,
    pub(super) cleared: &'a mut ClearedImages,
    pub(super) pool: &'a mut DamageRectsPool,
}

/// The kept frame a frame's damage is measured against.
#[derive(Clone, Copy)]
pub(super) enum Keeper {
    // The renderer's composition target, copied whole into `image` when it
    // takes the frame for a swapchain image.
    Composition {
        image: Option<PresentedImage>,
    },
    /// A swapchain image.
    Image(PresentedImage),
    // The frame drawn last into an image whose pixels the renderer does not
    // know: one that comes cleared, or `image` of a swapchain; `keeping`
    // when the composition target takes a copy of this frame to keep.
    Cleared {
        keeping: bool,
        image: Option<PresentedImage>,
    },
}

/// What a frame changes against the frame its target kept, what it draws
/// for that, and which target kept it.
#[derive(Clone)]
pub(super) struct FrameDamagePlan {
    pub(super) damage: Damage,
    pub(super) repaint: Repaint,
    pub(super) keeper: Keeper,
    /// The frame as its target holds it once drawn.
    pub(super) held: Held,
    /// Whether the frame draws whole as the first of its target's frames
    /// whose frame before is known.
    pub(super) baseline: bool,
    // Why the frame draws whole for the target's sake.
    pub(super) own_sake: Option<OwnSake>,
    // The parts of the target's frame drawn with stand-ins that the frame
    // leaves as they are until a pipeline lands.
    pub(super) stand_ins: Damage,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum FrameStandIns {
    None,
    Drew,
}

impl FrameDamagePlan {
    // A frame that changes `since` in the target `keeper` names, which
    // holds `held` once the frame is drawn: it draws what it changes.
    pub(super) fn new(since: Since, keeper: Keeper, held: Held) -> Self {
        let repaint = since.damage.repaint();
        let stand_ins = kept_stand_ins(&since);
        Self {
            damage: since.damage,
            repaint,
            keeper,
            held,
            baseline: since.baseline,
            own_sake: since.own_sake,
            stand_ins,
        }
    }

    // The same frame drawn whole, whatever it changes.
    pub(super) fn whole(mut self, pool: &mut DamageRectsPool) -> Self {
        pool.give_repaint(std::mem::replace(&mut self.repaint, Repaint::Whole));
        pool.give_damage(std::mem::replace(&mut self.stand_ins, Damage::NONE));
        self
    }

    // The same frame drawn over a swapchain image, which changes `over`
    // there. Moves `over.damage` into `repaint` and returns replaced render
    // buffers to `pool`.
    fn over(mut self, over: Since, pool: &mut DamageRectsPool) -> Self {
        let stand_ins = kept_stand_ins(&over);
        let repaint = over.damage.into_repaint();
        pool.give_damage(over.stand_ins);
        pool.give_repaint(std::mem::replace(&mut self.repaint, repaint));
        pool.give_damage(std::mem::replace(&mut self.stand_ins, stand_ins));
        self
    }

    // Returns every render-owned buffer held by this plan to `pool`.
    pub(super) fn recycle(self, pool: &mut DamageRectsPool) {
        pool.give_damage(self.damage);
        pool.give_repaint(self.repaint);
        pool.give_damage(self.stand_ins);
        pool.give_held(Some(self.held));
    }

    // Whether the frame leaves parts of its target drawn with stand-ins.
    pub(super) fn keeps_stand_ins(&self) -> bool {
        !self.stand_ins.is_none()
    }

    // Whether the frame draws nothing over the stand-ins its target shows. The
    // kept layers and shadows do not age by it: the frame that draws the
    // landed pipelines reads them, however many frames wait for it.
    pub(super) fn waits_undrawn(&self) -> bool {
        self.keeps_stand_ins() && self.repaint == Repaint::Nothing
    }

    // The frame as its target holds it once drawn: with the stand-ins it
    // kept and, while it may show `stand_ins`, the parts it drew, the whole
    // window when it drew whole.
    pub(super) fn held_with(&self, stand_ins: FrameStandIns, pool: &mut DamageRectsPool) -> Held {
        let drawn = match (&self.repaint, stand_ins) {
            (Repaint::Window(rects), FrameStandIns::Drew) => Damage::Part(rects.clone()),
            (Repaint::Whole, FrameStandIns::Drew) => Damage::Full,
            _ => Damage::NONE,
        };
        self.held
            .clone()
            .with_stand_ins(&self.stand_ins, pool)
            .with_stand_ins(&drawn, pool)
    }

    // Keeps the frame of the plan in its target as `held`, none when it did
    // not draw there; returns the oldest packet the window's next frame
    // finds in its target with the parts it draws again, `None` when a
    // target holds none known. Recycles the plan's render-owned buffers.
    pub(super) fn keep(self, held: Option<Held>, keepers: Keepers<'_>) -> Option<HeldWindow> {
        let Keepers {
            composition,
            swapchain,
            cleared,
            pool,
        } = keepers;
        let Self {
            damage,
            repaint,
            keeper,
            held: plan_held,
            stand_ins,
            ..
        } = self;
        let result = match keeper {
            Keeper::Image(image) => {
                swapchain.record(image, held, pool);
                swapchain.held(pool)
            }
            Keeper::Composition { image } => {
                if let Some(image) = image {
                    swapchain.record(image, held.clone(), pool);
                }
                let window = composition.and_then(|kept| {
                    pool.give_held(std::mem::replace(kept, held));
                    kept.as_ref().map(Held::window)
                });
                if image.is_none() || swapchain.may_hand_out_unknown() {
                    window
                } else {
                    swapchain.held(pool)
                }
            }
            Keeper::Cleared { keeping, image } => {
                if let Some(image) = image {
                    swapchain.record(image, held.clone(), pool);
                }
                pool.give_held(std::mem::replace(&mut cleared.kept, held));
                let window = composition.and_then(|kept| {
                    if keeping {
                        cleared.hand_over(kept, pool);
                    }
                    cleared
                        .copied
                        .then(|| kept.as_ref().map(Held::window))
                        .flatten()
                });
                if image.is_none() || swapchain.may_hand_out_unknown() {
                    window
                } else {
                    swapchain.held(pool)
                }
            }
        };
        if let Some(window) = &result {
            pool.retain_damage(&window.stand_ins);
        }
        pool.give_damage(damage);
        pool.give_repaint(repaint);
        pool.give_damage(stand_ins);
        pool.give_held(Some(plan_held));
        result
    }

    // How `packet` went into the target the plan draws it into.
    pub(super) fn drawn(&self, packet: &FramePacket) -> TargetDrawn {
        TargetDrawn {
            damage: DrawnKind::of(&self.damage),
            skipped: packet.skipped,
            knew_before: !self.baseline,
            own_sake: self.own_sake,
        }
    }
}

// The stand-ins a frame that changes `since` keeps: none when it draws
// whole.
fn kept_stand_ins(since: &Since) -> Damage {
    match &since.damage {
        Damage::Part(_) => since.stand_ins.clone(),
        Damage::Full | Damage::Skipped => Damage::NONE,
    }
}

// Whether `plan` draws only where `packet` holds every draw.
pub(super) fn admits(plan: Option<&FrameDamagePlan>, packet: &FramePacket) -> bool {
    packet
        .culled
        .as_ref()
        .is_none_or(|region| plan.is_some_and(|plan| plan.repaint.within(region)))
}

// Counts what a frame of `plan` changes and draws of a page of `viewport`
// in `stats`.
pub(super) fn count_damage(
    plan: Option<&FrameDamagePlan>,
    viewport: (u32, u32),
    stats: &FrameStats,
) {
    stats.set_damage(plan.map_or(FrameDamage::Untracked, |plan| plan.damage.stats()));
    let repainted_pixels = plan.map_or_else(
        || Repaint::Whole.pixels(viewport),
        |plan| plan.repaint.pixels(viewport),
    );
    stats.repainted_pixels.set(repainted_pixels);
    stats
        .kept_stand_in_pixels
        .set(plan.map_or(0, |plan| plan.stand_ins.repaint().pixels(viewport)));
}

// Whether the surface already shows the packet's frame, carrying any producer
// damage buffer displaced from `FrameDamages` back to the producer's pool.
pub(crate) enum ShowsResult {
    Shown(Option<Arc<OwnedRects>>),
    Changed(Option<Arc<OwnedRects>>),
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "the window frame plan in damage_plan"
)]
impl GpuRenderer {
    // Where the frame of `packet` renders, into `image` of the surface of
    // `surface_epoch`: straight into an image that can take it, unless the
    // image's pixels may not be known to the renderer and the composition
    // target keeps the frame for it; else into the composition target.
    pub(super) fn frame_root(
        &mut self,
        output: FrameOutput<'_>,
        viewport: (u32, u32),
        packet: &FramePacket,
        surface_epoch: u64,
    ) -> FrameRoot {
        if let ImageContent::Numbered(_) = output.image {
            self.damage
                .swapchain
                .begin(surface_epoch, &mut self.damage.pool);
        }
        if let (OutputMode::Display, Some(view), Some((texture, view_format))) =
            (output.mode, output.view, output.texture)
            && surface_is_direct_root(
                (texture, view_format),
                self.pipelines.composition_format,
                viewport,
                packet.reads_page(),
            )
        {
            let image = Rc::new(OffscreenTarget::from_surface(texture.clone(), view.clone()));
            if self.damage.cleared.copied {
                if self.copy_serves(output.image) {
                    return FrameRoot::Composition {
                        composition: self.take_composition_target(viewport.0, viewport.1),
                        cleared: Some(image),
                    };
                }
                // Every image of the swapchain holds a frame it follows:
                // frames draw straight into their images again.
                if matches!(output.image, ImageContent::Numbered(_)) {
                    self.release_kept_copy();
                }
            }
            return FrameRoot::Surface { image, keep: None };
        }
        FrameRoot::Composition {
            composition: self.take_composition_target(viewport.0.max(1), viewport.1.max(1)),
            cleared: None,
        }
    }

    // Whether a frame into an image of `content` takes the frame from the
    // composition target's copy while the target keeps one: an image that
    // comes cleared, or any image of a swapchain that may still hand out
    // one holding no frame, so the copy stays the frame presented last.
    fn copy_serves(&self, content: ImageContent) -> bool {
        match content {
            ImageContent::Cleared => true,
            ImageContent::Numbered(_) => {
                self.damage.swapchain.may_hand_out_unknown()
                    || self
                        .damage
                        .cleared
                        .catch_up_from
                        .is_some_and(|frame| self.damage.swapchain.holds_frame_before(frame))
            }
            ImageContent::Untracked => false,
        }
    }

    // What `packet` changes against the frame `frame_root` kept: a frame
    // displayed through the composition target, or into a swapchain `image`
    // that holds an earlier frame, draws only that, while a screenshot is
    // drawn whole and so is a frame into any other presentable image. An
    // image whose pixels the renderer does not know, one that comes cleared
    // or one a swapchain hands out before it holds a frame, takes the frame
    // from the composition target while the frames change a small part of a
    // heavy window. A frame whose scenes leave their depth with the host
    // draws whole.
    pub(super) fn damage_of(
        &mut self,
        packet: &FramePacket,
        frame_root: &mut FrameRoot,
        output_mode: OutputMode,
        viewport: (u32, u32),
        image: ImageContent,
    ) -> Option<FrameDamagePlan> {
        let plan = self.kept_damage(packet, frame_root, output_mode, viewport, image)?;
        Some(self.depth_targets.host_plan(plan, &mut self.damage.pool))
    }

    // What `packet` changes against the frame `frame_root` kept, as
    // `damage_of` says, whatever the host's depth.
    fn kept_damage(
        &mut self,
        packet: &FramePacket,
        frame_root: &mut FrameRoot,
        output_mode: OutputMode,
        viewport: (u32, u32),
        image: ImageContent,
    ) -> Option<FrameDamagePlan> {
        let frame = self.frame_window(packet, viewport, self.pipelines.landings_at_frame_start());
        let held = frame.held();
        let swapchain_image = match image {
            ImageContent::Numbered(image) => Some(image),
            ImageContent::Cleared | ImageContent::Untracked => None,
        };
        match frame_root {
            FrameRoot::Composition { composition, .. }
                if matches!(output_mode, OutputMode::Screenshot) =>
            {
                self.damage.pool.give_held(composition.kept.take());
                None
            }
            FrameRoot::Composition {
                composition,
                cleared: Some(cleared),
            } => {
                let damage = self.damage.cleared.copied_damage(
                    &self.damage.frame_damages,
                    composition.kept.as_ref(),
                    &frame,
                    &mut self.damage.pool,
                );
                if catches_up(&damage, &frame) {
                    self.damage.cleared.catch_up_from = Some(packet.frame_id);
                }
                // A culled packet holds the draws of a part of the window:
                // one that needs the whole window goes back unchanged, and
                // the whole packet decides.
                if keeps_copy(&damage, &frame) || packet.culled.is_some() {
                    let keeper = Keeper::Composition {
                        image: swapchain_image,
                    };
                    return Some(FrameDamagePlan::new(damage, keeper, held));
                }
                // The frame changes most of the window, or costs less drawn
                // whole than copied: it draws straight into the image, and
                // the composition target lets the frame go.
                self.damage.cleared.let_go();
                *frame_root = FrameRoot::Surface {
                    image: Rc::clone(cleared),
                    keep: None,
                };
                let keeper = Keeper::Cleared {
                    keeping: false,
                    image: swapchain_image,
                };
                Some(FrameDamagePlan::new(damage, keeper, held).whole(&mut self.damage.pool))
            }
            FrameRoot::Composition { composition, .. } => {
                // The swapchain image the frame is copied into holds a frame
                // the history does not follow.
                self.damage.swapchain.forget(&mut self.damage.pool);
                let damage = self.damage.frame_damages.since(
                    composition.kept.as_ref(),
                    &frame,
                    &mut self.damage.pool,
                );
                let keeper = Keeper::Composition { image: None };
                Some(FrameDamagePlan::new(damage, keeper, held))
            }
            FrameRoot::Surface { keep, .. } => {
                let plan = self.damage.straight_damage(&frame, image)?;
                if let Keeper::Cleared { keeping: true, .. } = plan.keeper {
                    *keep = Some(self.take_composition_target(viewport.0, viewport.1));
                }
                Some(plan)
            }
        }
    }

    // Keeps what `packet`, of a window of `viewport`, changes, for the
    // targets that hold an earlier frame, returning any displaced producer
    // buffer through `returns`.
    pub(super) fn note_damage(
        &mut self,
        packet: &FramePacket,
        viewport: (u32, u32),
        returns: &mut RenderReturns,
    ) {
        if let Some(buf) = self.damage.note_damage(packet, viewport) {
            returns.recycled_damage = Some(buf);
        }
    }

    // Recycles an unadmitted plan, restores any composition target, and
    // cancels `packet` with `CancelReason::NeedsWhole`.
    pub(super) fn reject_unadmitted_plan(
        &mut self,
        plan: Option<FrameDamagePlan>,
        frame_root: FrameRoot,
        packet: FramePacket,
        returns: &mut RenderReturns,
    ) {
        if let Some(plan) = plan {
            plan.recycle(&mut self.damage.pool);
        }
        if let Some(composition) = frame_root.into_composition() {
            self.composition_target = Some(composition);
        }
        Self::cancel_packet(packet, CancelReason::NeedsWhole, returns);
    }

    // Whether `packet` draws what the surface shows, so it takes no image and
    // no present; the frame then closes as drawn for the renderer's warm-up.
    // Carries any displaced producer buffer for return to the producer's pool.
    pub(super) fn trim_idle_uploads(&mut self, submit: &mut super::FrameSubmit) {
        submit.executor.upload_allocators.trim_idle();
        self.viewport_uniforms.uploads.trim_idle();
        self.run_store.arena.trim_idle();
        self.text.glyph_run_arena.trim_idle();
        self.layer_cache.trim_idle_disk();
    }

    pub(crate) fn shows(
        &mut self,
        submit: &mut super::FrameSubmit,
        packet: &FramePacket,
        viewport: (u32, u32),
    ) -> ShowsResult {
        let setting = self
            .text
            .frame_setting(packet.clear_color(), packet.debug_toggles);
        let deferred_due = self.pipelines.deferred_fill_due(self.warmup_due_in());
        let landings = self
            .pipelines
            .landings()
            .saturating_add(u64::from(deferred_due));
        let (shown, displaced) = self.damage.shows(packet, viewport, setting, landings);
        if shown && !deferred_due {
            self.history.skip_frame();
            // Reclaim completed submissions while the surface stays idle, and
            // advance kept-pixel readbacks for outputs still shown on screen.
            let poll_status = crate::apple_pool::drain_after(|| {
                self.layer_cache.skip_frame();
                self.device.poll(wgpu::PollType::Poll)
            });
            #[cfg(not(target_arch = "wasm32"))]
            if matches!(poll_status, Ok(wgpu::PollStatus::Poll)) {
                self.history.keep_draining();
            } else {
                self.history.finish_draining();
            }
            #[cfg(target_arch = "wasm32")]
            let _ = poll_status;
            self.trim_idle_uploads(submit);
            ShowsResult::Shown(displaced)
        } else {
            ShowsResult::Changed(displaced)
        }
    }

    fn presented_keeps_stand_ins(&self) -> bool {
        self.composition_target
            .as_ref()
            .and_then(|target| target.kept.as_ref())
            .is_some_and(Held::keeps_stand_ins)
            || self.damage.swapchain.presented_keeps_stand_ins()
            || self
                .damage
                .cleared
                .kept
                .as_ref()
                .is_some_and(Held::keeps_stand_ins)
    }

    // `packet` as a frame of `viewport` that counts `landings`.
    pub(super) fn frame_window<'p>(
        &self,
        packet: &'p FramePacket,
        viewport: (u32, u32),
        landings: u64,
    ) -> FrameWindow<'p> {
        FrameWindow {
            packet,
            viewport,
            setting: self
                .text
                .frame_setting(packet.clear_color(), packet.debug_toggles),
            landings,
        }
    }

    // Keeps the frame of `plan` just drawn into its target, with the parts
    // it drew marked while it may show a stand-in. A frame that draws
    // nothing into a presentable image submits nothing, and is drawn.
    pub(super) fn keep_window(
        &mut self,
        plan: Option<FrameDamagePlan>,
        submitted: Option<bool>,
        stand_ins_at_start: crate::frame::StandInMark,
    ) -> Option<HeldWindow> {
        let drew_interim = self.stand_in_mark() != stand_ins_at_start;
        let Some(plan) = plan else {
            if drew_interim || self.pipelines.drew_placeholder.get() {
                self.pipelines.arm_awaited_landing(
                    &self.effect_renderer,
                    crate::pipeline_compiler::BarrierUpdate::Replace,
                );
            } else if submitted == Some(true) && !self.presented_keeps_stand_ins() {
                self.pipelines.clear_awaited_landing();
            }
            return None;
        };
        if plan.keeps_stand_ins() {
            self.pipelines.await_landing_over_stand_ins();
        }
        let drawn = match submitted {
            Some(submitted) => submitted || plan.repaint == Repaint::Nothing,
            None => false,
        };
        let stand_ins = if self.frame_stats.drew_stand_in() || drew_interim {
            FrameStandIns::Drew
        } else {
            FrameStandIns::None
        };
        // Without a placeholder, fallback triangles, an instant draw or an
        // interim cached read in this frame (or interim stand-ins kept from an
        // earlier frame), any stand-ins are general or universal pipelines,
        // which draw the bytes of their specializations.
        let pixels = if drew_interim || plan.keeps_stand_ins() {
            StandInPixels::Interim
        } else {
            StandInPixels::Final
        };
        if pixels == StandInPixels::Interim || self.pipelines.drew_placeholder.get() {
            self.pipelines.arm_awaited_landing(
                &self.effect_renderer,
                if plan.keeps_stand_ins() || !drawn {
                    crate::pipeline_compiler::BarrierUpdate::Merge
                } else {
                    crate::pipeline_compiler::BarrierUpdate::Replace
                },
            );
        } else if drawn {
            self.pipelines.clear_awaited_landing();
        }
        let held = drawn.then(|| {
            plan.held_with(stand_ins, &mut self.damage.pool)
                .with_stand_in_pixels(pixels)
        });
        let keepers = Keepers {
            composition: self
                .composition_target
                .as_mut()
                .map(|target| &mut target.kept),
            swapchain: &mut self.damage.swapchain,
            cleared: &mut self.damage.cleared,
            pool: &mut self.damage.pool,
        };
        plan.keep(held, keepers)
    }

    /// Lets go of the copy of the last frame the renderer keeps for a
    /// surface whose images come cleared, as a WebGPU canvas's do: for a
    /// runtime whose app holds still, so the copy's window of memory goes.
    /// The next frame draws whole into its image.
    pub(crate) fn release_kept_copy(&mut self) {
        if !self.damage.cleared.copied {
            return;
        }
        match self.composition_target.take() {
            Some(mut composition) => self
                .damage
                .cleared
                .take_back(&mut composition.kept, &mut self.damage.pool),
            None => self.damage.cleared.let_go(),
        }
    }

    // Discards every kept frame record across composition, cleared-copy, and
    // swapchain histories so the next frame draws whole after a failed async
    // browser submit.
    #[cfg(target_arch = "wasm32")]
    pub(super) fn invalidate_kept_damage(&mut self) {
        self.release_kept_copy();
        if let Some(composition) = self.composition_target.as_mut() {
            self.damage.pool.give_held(composition.kept.take());
        }
        self.damage.pool.give_held(self.damage.cleared.kept.take());
        self.damage.swapchain.forget(&mut self.damage.pool);
    }

    // Frees non-essential GPU textures and idle pools when a host hides or
    // warns of memory pressure.
    pub(crate) fn release_idle_memory(&mut self, all: bool) {
        self.release_kept_copy();
        self.composition_target = None;
        self.deferred_offscreen_releases.clear();
        self.effect_renderer.clear_offscreen_pool();
        self.surface_atlases.clear();
        self.depth_targets.clear();
        self.sampled_targets.clear();
        self.shadow_surfaces.clear();
        self.transparent_sources.clear_sized();
        #[cfg(not(target_arch = "wasm32"))]
        crate::shared_shader::clear_parsed_cache();
        if all {
            self.layer_cache.clear_for_memory_pressure();
        } else {
            self.layer_cache.evict_unused();
        }
    }
}
