// Pending pipelines a retained layer or blurred shadow drew while waiting for.
//
// Each entry keeps handles to the specific pipelines its stand-in drew in place
// of. When unrelated pipelines land on background threads, entries whose own
// pipelines are already ready stay cached and entries whose own pipelines are
// still compiling stay cached until those pipelines land, bounding fills over a
// launch to at most two per layer.

use std::{
    cell::{Cell, RefCell},
    sync::{Arc, OnceLock},
};

use smallvec::SmallVec;

use crate::{
    fill_budget::Deferral,
    fixed_pipeline::FixedPipeline,
    lazy_resource::{LazyGpuResource, Pending},
    render::ShapePipelineKey,
    run_store::segment_holds_arcs,
    scenes::SceneView,
};

// What landed before this frame started.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FrameLanding {
    pub(crate) any_landed: bool,
    pub(crate) deferred: DeferredFills,
    pub(crate) live_epoch: u64,
}

// The draws that took a stand-in while their pipelines compiled.
pub(crate) struct StandIns {
    // how many so far
    drawn: Cell<u64>,
    // whether one was drawn since the kept layers and blurred shadows were
    // last dropped, or an interim entry remains in a cache
    kept: Cell<bool>,
    // compiler live epoch last observed at frame start while stand-ins were kept
    #[cfg(not(target_arch = "wasm32"))]
    live_epoch: Cell<u64>,
    // the later frame that fills a kept shader output this frame left
    pub(crate) deferred: Cell<Option<Deferral>>,
    // the frames that did, each counted as a landing by the frame after it
    pub(crate) deferrals: Cell<u64>,
    // pending pipelines recorded during the current frame
    pending: RefCell<Vec<PendingPipeline>>,
}

impl Default for StandIns {
    fn default() -> Self {
        Self {
            drawn: Cell::new(0),
            kept: Cell::new(false),
            #[cfg(not(target_arch = "wasm32"))]
            live_epoch: Cell::new(1),
            deferred: Cell::new(None),
            deferrals: Cell::new(0),
            pending: RefCell::new(Vec::new()),
        }
    }
}

impl StandIns {
    pub(crate) fn note(&self, dep: PendingPipeline) {
        self.drawn.set(self.drawn.get() + 1);
        self.kept.set(true);
        self.pending.borrow_mut().push(dep);
    }

    pub(crate) fn note_many(&self, deps: &[PendingPipeline]) {
        self.drawn.set(self.drawn.get() + 1);
        self.kept.set(true);
        let mut pending = self.pending.borrow_mut();
        if deps.is_empty() {
            pending.push(PendingPipeline::any_landing());
        } else {
            pending.extend(deps.iter().cloned());
        }
    }

    pub(crate) fn clear_frame_log(&self) {
        self.pending.borrow_mut().clear();
    }

    pub(crate) fn pending_len(&self) -> usize {
        self.pending.borrow().len()
    }

    pub(crate) fn extend_pending_since(
        &self,
        start: usize,
        out: &mut SmallVec<[PendingPipeline; 2]>,
    ) {
        let pending = self.pending.borrow();
        if let Some(slice) = pending.get(start..) {
            out.extend(slice.iter().cloned());
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn extend_frame_pending(&self, out: &mut Vec<PendingPipeline>) {
        out.extend(self.pending.borrow().iter().cloned());
    }

    pub(crate) fn drawn(&self) -> u64 {
        self.drawn.get()
    }

    pub(crate) fn kept(&self) -> bool {
        self.kept.get()
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[inline]
    pub(crate) fn last_live_epoch(&self) -> u64 {
        self.live_epoch.get()
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[inline]
    pub(crate) fn advance_live_epoch(&self, epoch: u64) -> bool {
        self.live_epoch.replace(epoch) != epoch
    }

    pub(crate) fn sync_kept(&self, retention: InterimRetention) {
        self.kept.set(retention == InterimRetention::Retained);
    }

    pub(crate) fn next_deferral(&self) -> DeferralGeneration {
        DeferralGeneration(self.deferrals.get().saturating_add(1))
    }

    pub(crate) fn take_deferred(&self) -> DeferredFills {
        let due = self.deferred.replace(None).is_some();
        let generation = if due {
            let bumped = self.deferrals.get().saturating_add(1);
            self.deferrals.set(bumped);
            bumped
        } else {
            self.deferrals.get()
        };
        DeferredFills {
            generation: DeferralGeneration(generation),
            due,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct DeferralGeneration(u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DeferredFills {
    generation: DeferralGeneration,
    due: bool,
}

impl DeferredFills {
    pub(crate) fn is_due(self) -> bool {
        self.due
    }

    pub(crate) fn satisfied(self, target: DeferralGeneration) -> bool {
        self.generation >= target
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum InterimRetention {
    Empty,
    Retained,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PendingKind {
    Shape(ShapePipelineKey),
    Glyph,
    Image,
    RRectShadow,
    // The conversion of the whole frame into its image.
    Output,
    Other,
}

// What shows in place of a draw until the pipeline it waits for lands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Meanwhile {
    // nothing, or the placeholder of an effect
    LeftOut,
    // its own picture, through a pipeline that was ready
    StoodIn,
}

#[derive(Clone)]
pub(crate) enum PendingPipeline {
    Pipeline {
        slot: Arc<OnceLock<wgpu::RenderPipeline>>,
        kind: PendingKind,
        queued_epoch: u64,
        meanwhile: Meanwhile,
    },
    Optional {
        slot: Arc<OnceLock<Option<wgpu::RenderPipeline>>>,
        kind: PendingKind,
        queued_epoch: u64,
    },
    // The compute pipeline that writes the trigonometry of arcs.
    Trig(Pending<wgpu::ComputePipeline>),
    // Left out by `FillBudget`; satisfied once `StandIns::deferrals` reaches
    // this generation, even when a sibling pipeline lands on a later frame with
    // no new deferral.
    DeferredFill(DeferralGeneration),
    // Conservative stand-in without a narrower pipeline handle; replaced on the
    // next landing.
    AnyLanding,
}

impl PendingPipeline {
    pub(crate) fn fixed(pipeline: &FixedPipeline, kind: PendingKind) -> Self {
        let pending = pipeline.pending();
        Self::Pipeline {
            slot: pending.value,
            kind,
            queued_epoch: pending.queued_epoch,
            meanwhile: Meanwhile::LeftOut,
        }
    }

    pub(crate) fn optional(
        slot: &LazyGpuResource<Option<wgpu::RenderPipeline>>,
        queued_epoch: u64,
    ) -> Self {
        let pending = slot.pending_at(queued_epoch);
        Self::Optional {
            slot: pending.value,
            kind: PendingKind::Other,
            queued_epoch: pending.queued_epoch,
        }
    }

    pub(crate) fn optional_pending(pending: Pending<Option<wgpu::RenderPipeline>>) -> Self {
        Self::Optional {
            slot: pending.value,
            kind: PendingKind::Other,
            queued_epoch: pending.queued_epoch,
        }
    }

    pub(crate) fn shape(key: ShapePipelineKey, pending: Pending<wgpu::RenderPipeline>) -> Self {
        Self::Pipeline {
            slot: pending.value,
            kind: PendingKind::Shape(key),
            queued_epoch: pending.queued_epoch,
            meanwhile: Meanwhile::LeftOut,
        }
    }

    pub(crate) fn deferred_fill(target: DeferralGeneration) -> Self {
        Self::DeferredFill(target)
    }

    pub(crate) fn any_landing() -> Self {
        Self::AnyLanding
    }

    // This wait, for a draw that another pipeline drew meanwhile.
    pub(crate) fn stood_in(mut self) -> Self {
        if let Self::Pipeline { meanwhile, .. } = &mut self {
            *meanwhile = Meanwhile::StoodIn;
        }
        self
    }

    pub(crate) fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (
                Self::Pipeline {
                    slot: a,
                    kind: kind_a,
                    queued_epoch: epoch_a,
                    meanwhile: meanwhile_a,
                },
                Self::Pipeline {
                    slot: b,
                    kind: kind_b,
                    queued_epoch: epoch_b,
                    meanwhile: meanwhile_b,
                },
            ) => {
                kind_a == kind_b
                    && epoch_a == epoch_b
                    && meanwhile_a == meanwhile_b
                    && Arc::ptr_eq(a, b)
            }
            (
                Self::Optional {
                    slot: a,
                    kind: kind_a,
                    queued_epoch: epoch_a,
                },
                Self::Optional {
                    slot: b,
                    kind: kind_b,
                    queued_epoch: epoch_b,
                },
            ) => kind_a == kind_b && epoch_a == epoch_b && Arc::ptr_eq(a, b),
            (Self::Trig(a), Self::Trig(b)) => {
                a.queued_epoch == b.queued_epoch && Arc::ptr_eq(&a.value, &b.value)
            }
            (Self::DeferredFill(a), Self::DeferredFill(b)) => a == b,
            (Self::AnyLanding, Self::AnyLanding) => true,
            _ => false,
        }
    }

    pub(crate) fn cancelled(&self, live_epoch: u64) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let (empty, epoch) = match self {
                Self::Pipeline {
                    slot, queued_epoch, ..
                } => (slot.get().is_none(), *queued_epoch),
                Self::Optional {
                    slot, queued_epoch, ..
                } => (slot.get().is_none(), *queued_epoch),
                Self::Trig(fill) => (fill.value.get().is_none(), fill.queued_epoch),
                Self::DeferredFill(_) | Self::AnyLanding => return false,
            };
            empty && epoch > 0 && epoch != live_epoch
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = live_epoch;
            false
        }
    }

    // The `Arc::as_ptr` address of the pipeline when draws stay without it
    // until the scene's other pipelines land too: what was left out appears
    // at once, and what stood in changes to its own pipeline as that lands.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn held_slot(&self) -> Option<usize> {
        match self {
            Self::Pipeline {
                slot,
                meanwhile: Meanwhile::LeftOut,
                ..
            } => Some(Arc::as_ptr(slot) as usize),
            Self::Optional { slot, .. } => Some(Arc::as_ptr(slot) as usize),
            Self::Pipeline { .. } | Self::Trig(_) | Self::DeferredFill(_) | Self::AnyLanding => {
                None
            }
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn is_any_landing(&self) -> bool {
        matches!(self, Self::AnyLanding)
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn hides_frame(&self) -> bool {
        matches!(
            self,
            Self::Pipeline {
                kind: PendingKind::Output,
                ..
            }
        )
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn is_deferred_fill(&self) -> bool {
        matches!(self, Self::DeferredFill(_))
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn pipeline_landed(&self) -> bool {
        match self {
            Self::Pipeline { slot, .. } => slot.get().is_some_and(wgpu::RenderPipeline::is_ready),
            Self::Optional { slot, .. } => slot
                .get()
                .is_some_and(|built| built.as_ref().is_none_or(wgpu::RenderPipeline::is_ready)),
            Self::Trig(fill) => fill.landed(),
            Self::DeferredFill(_) | Self::AnyLanding => true,
        }
    }

    pub(crate) fn landed(&self, deferred: DeferredFills) -> bool {
        match self {
            Self::Pipeline { slot, .. } => slot.get().is_some_and(wgpu::RenderPipeline::is_ready),
            Self::Optional { slot, .. } => slot
                .get()
                .is_some_and(|built| built.as_ref().is_none_or(wgpu::RenderPipeline::is_ready)),
            Self::Trig(fill) => fill.landed(),
            Self::DeferredFill(target) => deferred.satisfied(*target),
            Self::AnyLanding => true,
        }
    }

    pub(crate) fn affects_scene(&self, scene: SceneView<'_>) -> bool {
        let kind = match self {
            Self::Pipeline { kind, .. } | Self::Optional { kind, .. } => *kind,
            Self::Trig(_) => return scene_holds_arcs(scene),
            Self::DeferredFill(_) | Self::AnyLanding => return true,
        };
        match kind {
            PendingKind::Shape(key) => {
                scene.runs().iter().any(|run| {
                    run.segment_records()
                        .any(|segment| key.may_draw_segment(segment))
                }) || scene
                    .solid_fills()
                    .iter()
                    .any(|fill| key.may_draw_segment(&fill.gpu_record().2))
            }
            PendingKind::Glyph => !scene.texts().is_empty(),
            // Large glyphs that miss the glyph atlas draw through image quads.
            PendingKind::Image => !scene.images().is_empty() || !scene.texts().is_empty(),
            PendingKind::RRectShadow => !scene.rrect_shadows().is_empty(),
            PendingKind::Output | PendingKind::Other => true,
        }
    }
}

fn scene_holds_arcs(scene: SceneView<'_>) -> bool {
    scene
        .runs()
        .iter()
        .any(|run| run.segment_records().any(segment_holds_arcs))
}

#[derive(Clone, Default)]
pub(crate) enum RetainedPixels {
    #[default]
    Final,
    Interim(SmallVec<[PendingPipeline; 2]>),
}

impl RetainedPixels {
    pub(crate) fn any_landing() -> Self {
        let mut deps = SmallVec::new();
        deps.push(PendingPipeline::any_landing());
        Self::Interim(deps)
    }

    pub(crate) fn from_deps(deps: impl IntoIterator<Item = PendingPipeline>) -> Self {
        let mut unique: SmallVec<[PendingPipeline; 2]> = SmallVec::new();
        for dep in deps {
            if !unique.iter().any(|existing| existing.same(&dep)) {
                unique.push(dep);
            }
        }
        if unique.is_empty() {
            Self::Final
        } else {
            Self::Interim(unique)
        }
    }

    pub(crate) fn is_final(&self) -> bool {
        matches!(self, Self::Final)
    }

    pub(crate) fn is_interim(&self) -> bool {
        !self.is_final()
    }

    pub(crate) fn deps(&self) -> &[PendingPipeline] {
        match self {
            Self::Final => &[],
            Self::Interim(deps) => deps,
        }
    }

    pub(crate) fn with(&self, other: &Self) -> Self {
        match (self, other) {
            (Self::Final, _) => other.clone(),
            (_, Self::Final) => self.clone(),
            (Self::Interim(left), Self::Interim(right)) => {
                Self::from_deps(left.iter().cloned().chain(right.iter().cloned()))
            }
        }
    }

    pub(crate) fn ready_to_replace(&self, deferred: DeferredFills, live_epoch: u64) -> bool {
        match self {
            Self::Final => false,
            Self::Interim(deps) => {
                deps.is_empty()
                    || deps.iter().any(|dep| dep.cancelled(live_epoch))
                    || deps.iter().all(|dep| dep.landed(deferred))
            }
        }
    }

    pub(crate) fn for_scene(&self, scene: SceneView<'_>) -> Self {
        match self {
            Self::Final => Self::Final,
            Self::Interim(deps) => {
                Self::from_deps(deps.iter().filter(|dep| dep.affects_scene(scene)).cloned())
            }
        }
    }
}
