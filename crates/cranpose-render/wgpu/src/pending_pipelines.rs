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
    pipeline_compiler::DemandSlot,
    render::ShapePipelineKey,
    scene::CompositorScene,
};

// What landed before this frame started.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FrameLanding {
    pub(crate) any_landed: bool,
    pub(crate) deferred: DeferredFills,
}

// The draws that took a stand-in while their pipelines compiled.
#[derive(Default)]
pub(crate) struct StandIns {
    // how many so far
    drawn: Cell<u64>,
    // whether one was drawn since the kept layers and blurred shadows were
    // last dropped, or an interim entry remains in a cache
    kept: Cell<bool>,
    // the later frame that fills a kept shader output this frame left
    pub(crate) deferred: Cell<Option<Deferral>>,
    // the frames that did, each counted as a landing by the frame after it
    pub(crate) deferrals: Cell<u64>,
    // pending pipelines recorded during the current frame
    pending: RefCell<Vec<PendingPipeline>>,
    // required non-effect pipelines missing from the current frame; while any
    // remain unready, presentation is held so visible pixels never degrade.
    held_required: RefCell<Vec<PendingPipeline>>,
}

impl StandIns {
    pub(crate) fn note(&self, dep: PendingPipeline) {
        self.drawn.set(self.drawn.get() + 1);
        self.kept.set(true);
        self.pending.borrow_mut().push(dep);
    }

    pub(crate) fn note_required(&self, dep: PendingPipeline) {
        self.held_required.borrow_mut().push(dep);
    }

    pub(crate) fn is_holding_frame(&self) -> bool {
        !self.held_required.borrow().is_empty()
    }

    #[cfg(target_arch = "wasm32")]
    pub(crate) fn required_settled(&self) -> bool {
        let held = self.held_required.borrow();
        !held.is_empty()
            && held
                .iter()
                .all(|dep| dep.landed(DeferredFills::Waiting) || dep.was_dropped())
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
        self.held_required.borrow_mut().clear();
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

    pub(crate) fn drawn(&self) -> u64 {
        self.drawn.get()
    }

    pub(crate) fn kept(&self) -> bool {
        self.kept.get()
    }

    pub(crate) fn sync_kept(&self, retention: InterimRetention) {
        self.kept.set(retention == InterimRetention::Retained);
    }

    pub(crate) fn take_deferred(&self) -> DeferredFills {
        let deferred = self.deferred.replace(None).is_some();
        if deferred {
            self.deferrals.set(self.deferrals.get() + 1);
            DeferredFills::Due
        } else {
            DeferredFills::Waiting
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DeferredFills {
    Waiting,
    Due,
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
    Other,
}

#[derive(Clone)]
pub(crate) enum PendingPipeline {
    Pipeline {
        slot: Arc<OnceLock<wgpu::RenderPipeline>>,
        demand: Option<DemandSlot>,
        kind: PendingKind,
    },
    Optional {
        slot: Arc<OnceLock<Option<wgpu::RenderPipeline>>>,
        demand: Option<DemandSlot>,
        kind: PendingKind,
    },
    // Left out by `FillBudget`; retried once the deferral fires.
    DeferredFill,
    // Conservative stand-in without a narrower pipeline handle; replaced on the
    // next landing.
    AnyLanding,
}

impl PendingPipeline {
    pub(crate) fn from_pending(pending: Pending<wgpu::RenderPipeline>, kind: PendingKind) -> Self {
        Self::Pipeline {
            slot: pending.value,
            demand: pending.demand,
            kind,
        }
    }

    pub(crate) fn fixed(pipeline: &FixedPipeline, kind: PendingKind) -> Self {
        let pending = pipeline.pending();
        Self::Pipeline {
            slot: pending.value,
            demand: pending.demand,
            kind,
        }
    }

    pub(crate) fn optional(slot: &LazyGpuResource<Option<wgpu::RenderPipeline>>) -> Self {
        let pending = slot.pending();
        Self::Optional {
            slot: pending.value,
            demand: pending.demand,
            kind: PendingKind::Other,
        }
    }

    pub(crate) fn optional_pending(pending: Pending<Option<wgpu::RenderPipeline>>) -> Self {
        Self::Optional {
            slot: pending.value,
            demand: pending.demand,
            kind: PendingKind::Other,
        }
    }

    pub(crate) fn shape(key: ShapePipelineKey, pending: Pending<wgpu::RenderPipeline>) -> Self {
        Self::Pipeline {
            slot: pending.value,
            demand: pending.demand,
            kind: PendingKind::Shape(key),
        }
    }

    pub(crate) fn deferred_fill() -> Self {
        Self::DeferredFill
    }

    pub(crate) fn any_landing() -> Self {
        Self::AnyLanding
    }

    pub(crate) fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (
                Self::Pipeline {
                    slot: a,
                    kind: kind_a,
                    ..
                },
                Self::Pipeline {
                    slot: b,
                    kind: kind_b,
                    ..
                },
            ) => kind_a == kind_b && Arc::ptr_eq(a, b),
            (
                Self::Optional {
                    slot: a,
                    kind: kind_a,
                    ..
                },
                Self::Optional {
                    slot: b,
                    kind: kind_b,
                    ..
                },
            ) => kind_a == kind_b && Arc::ptr_eq(a, b),
            (Self::DeferredFill, Self::DeferredFill) | (Self::AnyLanding, Self::AnyLanding) => true,
            _ => false,
        }
    }

    pub(crate) fn touch_demand(&self, frame: u64) {
        match self {
            Self::Pipeline {
                demand: Some(demand),
                ..
            }
            | Self::Optional {
                demand: Some(demand),
                ..
            } if demand.is_queued() => {
                demand.touch(frame);
            }
            _ => {}
        }
    }

    pub(crate) fn was_dropped(&self) -> bool {
        match self {
            Self::Pipeline { slot, demand, .. } => {
                slot.get().is_none() && demand.as_ref().is_some_and(DemandSlot::was_dropped)
            }
            Self::Optional { slot, demand, .. } => {
                slot.get().is_none() && demand.as_ref().is_some_and(DemandSlot::was_dropped)
            }
            Self::DeferredFill | Self::AnyLanding => false,
        }
    }

    pub(crate) fn landed(&self, deferred: DeferredFills) -> bool {
        match self {
            Self::Pipeline { slot, .. } => slot.get().is_some_and(wgpu::RenderPipeline::is_ready),
            Self::Optional { slot, .. } => slot
                .get()
                .is_some_and(|built| built.as_ref().is_none_or(wgpu::RenderPipeline::is_ready)),
            Self::DeferredFill => deferred == DeferredFills::Due,
            Self::AnyLanding => true,
        }
    }

    pub(crate) fn affects_scene(&self, scene: &CompositorScene) -> bool {
        let kind = match self {
            Self::Pipeline { kind, .. } | Self::Optional { kind, .. } => *kind,
            Self::DeferredFill | Self::AnyLanding => return true,
        };
        match kind {
            PendingKind::Shape(key) => scene.runs.iter().any(|run| {
                run.segment_records()
                    .any(|segment| key.may_draw_segment(segment))
            }),
            PendingKind::Glyph => !scene.texts.is_empty(),
            // Large glyphs that miss the glyph atlas draw through image quads.
            PendingKind::Image => !scene.images.is_empty() || !scene.texts.is_empty(),
            PendingKind::RRectShadow => !scene.rrect_shadows.is_empty(),
            PendingKind::Other => true,
        }
    }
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

    pub(crate) fn has_dropped_demand(&self) -> bool {
        self.deps().iter().any(PendingPipeline::was_dropped)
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

    pub(crate) fn ready_to_replace(&self, deferred: DeferredFills) -> bool {
        match self {
            Self::Final => false,
            Self::Interim(deps) => deps.is_empty() || deps.iter().all(|dep| dep.landed(deferred)),
        }
    }

    pub(crate) fn for_scene(&self, scene: &CompositorScene) -> Self {
        match self {
            Self::Final => Self::Final,
            Self::Interim(deps) => {
                Self::from_deps(deps.iter().filter(|dep| dep.affects_scene(scene)).cloned())
            }
        }
    }
}
