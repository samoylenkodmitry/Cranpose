use std::sync::{
    Mutex, MutexGuard, OnceLock,
    atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering},
};

const LANDING_IDLE: u8 = 0;
const LANDING_AWAITING: u8 = 1;
const LANDING_LANDED: u8 = 2;
// Awaiting, with no build left: a panic ended the one the frame waits for.
const LANDING_NONE_LEFT: u8 = 3;

// The bits of `Landing::holds`: what the scene keeps out of a frame, and
// whether the frame being drawn missed a pipeline.
const HOLD_NONE: u8 = 0;
const HOLD_SLOTS: u8 = 1;
const HOLD_EFFECTS: u8 = 2;
const HOLD_SCENE: u8 = HOLD_SLOTS | HOLD_EFFECTS;
const FRAME_MISSED: u8 = 4;

use super::BarrierUpdate;
use crate::pending_pipelines::PendingPipeline;

#[derive(Clone, Copy, PartialEq, Eq)]
enum BarrierRelease {
    WhenSatisfied,
    Force,
}

struct SceneSwapBarrier {
    deps: Vec<PendingPipeline>,
    // The sorted unique `PendingPipeline::held_slot` of `deps`, but for those
    // that the frame drew after all, held back until every pipeline in the
    // scene's batch is ready.
    held_slots: Vec<usize>,
    live_epoch: u64,
}

impl SceneSwapBarrier {
    fn is_satisfied(&self) -> bool {
        self.deps.is_empty()
            || self.deps.iter().any(|dep| dep.cancelled(self.live_epoch))
            || self.deps.iter().all(PendingPipeline::pipeline_landed)
    }

    fn has_landed(&self) -> bool {
        self.deps.iter().any(PendingPipeline::pipeline_landed)
    }
}

// A slot that the frame being drawn missed. A pipeline can land inside the
// frame, and a later draw of the frame takes it.
struct MissedSlot {
    slot: usize,
    taken: bool,
}

// Tells a renderer that drew a placeholder when a pipeline lands, so it
// draws again with the pipeline instead of the placeholder.
#[derive(Default)]
pub(crate) struct Landing {
    pub(super) queued: AtomicU64,
    built: AtomicU64,
    // Those of `built` that a panic ended. They left no pipeline.
    lost: AtomicU64,
    // Single-atomic state machine (IDLE -> AWAITING or NONE_LEFT -> LANDED -> IDLE) so
    // clearing an await cannot race with a concurrent completion setting landed.
    state: AtomicU8,
    holds: AtomicU8,
    missed: Mutex<Vec<MissedSlot>>,
    barrier_active: AtomicBool,
    frozen_built: AtomicU64,
    barrier_releases: AtomicU64,
    barrier: Mutex<Option<SceneSwapBarrier>>,
    wake: OnceLock<Box<dyn Fn() + Send + Sync>>,
}

impl Landing {
    // The pipelines the background threads have built. The load is `SeqCst` for
    // `await_barrier`: a processor may do it ahead of the store to
    // `barrier_active` otherwise, and miss the build that did not see that store.
    pub(crate) fn built(&self) -> u64 {
        self.built.load(Ordering::SeqCst)
    }

    // The landing count visible to frame damage and cache invalidation: frozen
    // while an atomic scene swap-in barrier awaits the full required set so
    // individual background completions never trigger partial redraws.
    pub(crate) fn visible_built(&self) -> u64 {
        if self.barrier_active.load(Ordering::Acquire) {
            self.frozen_built.load(Ordering::Acquire)
        } else {
            self.built
                .load(Ordering::Acquire)
                .saturating_add(self.barrier_releases.load(Ordering::Acquire))
        }
    }

    // Whether a queued pipeline has not been built yet.
    pub(crate) fn in_flight(&self) -> bool {
        self.queued.load(Ordering::Acquire) != self.built()
    }

    // Whether a frame drawn now may still stand in for a queued pipeline. The
    // thread that builds the last one counts it before it lets the scene go.
    pub(crate) fn unsettled(&self) -> bool {
        self.in_flight() || self.barrier_active()
    }

    // Whether the last frame waits for nothing but builds that a panic ended.
    pub(crate) fn waits_in_vain(&self) -> bool {
        self.state.load(Ordering::Acquire) == LANDING_NONE_LEFT
    }

    pub(crate) fn barrier_active(&self) -> bool {
        self.barrier_active.load(Ordering::Acquire)
    }

    pub(crate) fn has_released_barrier(&self) -> bool {
        self.barrier_releases.load(Ordering::Acquire) > 0
    }

    // Holds effect and shader pipelines on Frame 0 of a `Compiled` relaunch so
    // ready base pipelines (shapes, glyphs, blits) draw at full speed while
    // effects and shaders swap in atomically at one frame boundary.
    pub(crate) fn hold_effects_for_first_screen(&self, mut fixed_effect_slots: Vec<usize>) {
        fixed_effect_slots.sort_unstable();
        fixed_effect_slots.dedup();
        *self
            .barrier
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(SceneSwapBarrier {
            deps: Vec::new(),
            held_slots: fixed_effect_slots,
            live_epoch: 0,
        });
        self.hold_scene(HOLD_EFFECTS);
    }

    // Replaces what the scene holds, and keeps the mark of the frame.
    fn hold_scene(&self, holds: u8) {
        self.holds
            .update(Ordering::SeqCst, Ordering::Acquire, |held| {
                (held & FRAME_MISSED) | holds
            });
    }

    fn missed(&self) -> MutexGuard<'_, Vec<MissedSlot>> {
        self.missed
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    // Notes that the frame left a draw out for each of `deps`.
    pub(crate) fn note_missed(&self, deps: &[PendingPipeline]) {
        {
            let mut missed = self.missed();
            for slot in deps.iter().filter_map(PendingPipeline::held_slot) {
                match missed.iter_mut().find(|miss| miss.slot == slot) {
                    Some(miss) => miss.taken = false,
                    None => missed.push(MissedSlot { slot, taken: false }),
                }
            }
            if !missed.is_empty() {
                self.holds.fetch_or(FRAME_MISSED, Ordering::SeqCst);
            }
        }
        #[cfg(feature = "test-support")]
        super::CompileHoldPoint::LeftOut.wait();
    }

    pub(crate) fn start_frame(&self) {
        if self.holds.load(Ordering::Acquire) & FRAME_MISSED != 0 {
            self.missed().clear();
            self.holds.fetch_and(!FRAME_MISSED, Ordering::SeqCst);
        }
    }

    pub(crate) fn holding_effects(&self) -> bool {
        self.holds.load(Ordering::Acquire) & HOLD_EFFECTS != 0
    }

    #[inline]
    pub(crate) fn holds_slots(&self) -> bool {
        self.holds.load(Ordering::Acquire) != HOLD_NONE
    }

    // Whether the scene's barrier holds the slot back. A draw asks this right
    // before it takes a pipeline, and notes the slot as missed when it finds
    // none.
    pub(crate) fn holds_slot(&self, slot_addr: usize) -> bool {
        let holds = self.holds.load(Ordering::Acquire);
        if holds & HOLD_SCENE != 0
            && self
                .barrier
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .as_ref()
                .is_some_and(|b| b.held_slots.binary_search(&slot_addr).is_ok())
        {
            return true;
        }
        if holds & FRAME_MISSED != 0
            && let Some(miss) = self.missed().iter_mut().find(|miss| miss.slot == slot_addr)
        {
            miss.taken = true;
        }
        false
    }

    // Lets no landing wake the host or age kept pixels until every compiling
    // pipeline in `deps` finishes (or cancels / drains), then counts them as
    // one. Draws `deps` left out wait for that too and appear together; draws
    // that stood in take their own pipeline in the first frame that finds it.
    pub(crate) fn await_barrier(
        &self,
        mut deps: Vec<PendingPipeline>,
        live_epoch: u64,
        since: u64,
        update: BarrierUpdate,
    ) {
        let mut guard = self
            .barrier
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let was_active = self.barrier_active.load(Ordering::Acquire);
        if update == BarrierUpdate::Merge
            && was_active
            && let Some(existing) = guard.take()
        {
            let mut merged = existing.deps;
            for dep in deps {
                if !merged.iter().any(|prev| prev.same(&dep)) {
                    merged.push(dep);
                }
            }
            deps = merged;
        }
        // What the frame drew stays on the screen while the rest compiles.
        let mut held_slots: Vec<usize> = {
            let missed = self.missed();
            let drawn = |slot: usize| missed.iter().any(|miss| miss.taken && miss.slot == slot);
            deps.iter()
                .filter_map(|dep| {
                    dep.held_slot()
                        .filter(|slot| !(dep.pipeline_landed() && drawn(*slot)))
                })
                .collect()
        };
        held_slots.sort_unstable();
        held_slots.dedup();
        let next_hold = if held_slots.is_empty() {
            HOLD_NONE
        } else {
            HOLD_SLOTS
        };
        let barrier = SceneSwapBarrier {
            deps,
            held_slots,
            live_epoch,
        };
        if let Some(state) = self.state_after(&barrier) {
            self.settle(guard, state);
            return;
        }
        if !was_active {
            self.frozen_built.store(since, Ordering::Release);
        }
        *guard = Some(barrier);
        self.hold_scene(next_hold);
        self.barrier_active.store(true, Ordering::SeqCst);
        self.state.store(LANDING_AWAITING, Ordering::SeqCst);
        // Re-check after publishing `barrier_active` and `LANDING_AWAITING`
        // (`SeqCst` pairs with `complete_inner` on the worker thread).
        match guard.as_ref().and_then(|barrier| self.state_after(barrier)) {
            Some(state) => self.settle(guard, state),
            None => drop(guard),
        }
    }

    // The state a frame ends in when no build is left to wait for. Another
    // frame would draw the same after a build that a panic ended, so it is due
    // only when some later build lands.
    fn state_after(&self, barrier: &SceneSwapBarrier) -> Option<u8> {
        // Read ahead of the slots: a build fills its slot before it counts.
        let none_left = !self.in_flight();
        if barrier.is_satisfied() {
            return Some(LANDING_LANDED);
        }
        none_left.then(|| {
            // A build can land beside a lost one while the frame that stood in
            // for both still ends. That one gets its frame.
            if self.lost.load(Ordering::Acquire) == 0 || barrier.has_landed() {
                LANDING_LANDED
            } else {
                LANDING_NONE_LEFT
            }
        })
    }

    // Releases the barrier, and only then says how the wait ended.
    fn settle(&self, barrier: MutexGuard<'_, Option<SceneSwapBarrier>>, state: u8) {
        self.release(barrier);
        self.state.store(state, Ordering::SeqCst);
    }

    fn release(&self, mut barrier: MutexGuard<'_, Option<SceneSwapBarrier>>) {
        *barrier = None;
        self.hold_scene(HOLD_NONE);
        self.barrier_releases.fetch_add(1, Ordering::SeqCst);
        self.barrier_active.store(false, Ordering::SeqCst);
    }

    // Waits for the next pipeline to land: a frame drew a placeholder.
    // One built since `since`, a count of `Self::visible_built` the frame read
    // when it started, has landed already.
    pub(crate) fn await_since(&self, since: u64) {
        self.clear_barrier_only();
        // SeqCst pairs with `complete_inner` across `built` and `state`.
        let _armed = self
            .state
            .try_update(Ordering::SeqCst, Ordering::Acquire, |state| {
                matches!(state, LANDING_IDLE | LANDING_NONE_LEFT).then_some(LANDING_AWAITING)
            });
        if self.visible_built() != since {
            let _landed = self.state.compare_exchange(
                LANDING_AWAITING,
                LANDING_LANDED,
                Ordering::AcqRel,
                Ordering::Acquire,
            );
        }
    }

    fn clear_barrier_only(&self) {
        if self.barrier_active.load(Ordering::Acquire)
            || self.holds.load(Ordering::Acquire) & HOLD_SCENE != 0
        {
            *self
                .barrier
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
            self.hold_scene(HOLD_NONE);
            self.barrier_active.store(false, Ordering::SeqCst);
        }
    }

    // Drops any stale await or landed mark once a drawn frame replaces all
    // stand-ins with final pixels.
    pub(crate) fn clear_await(&self) {
        self.clear_barrier_only();
        self.state.store(LANDING_IDLE, Ordering::Release);
    }

    // Whether a pipeline landed since a frame drew a placeholder; reading
    // it clears it.
    pub(crate) fn take_landed(&self) -> bool {
        self.state
            .compare_exchange(
                LANDING_LANDED,
                LANDING_IDLE,
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .is_ok()
    }

    // Calls `wake` when an awaited pipeline lands, from the thread that
    // built it. Only the first call installs.
    pub(crate) fn wake_with(&self, wake: Box<dyn Fn() + Send + Sync>) {
        let _ = self.wake.set(wake);
    }

    // Whether a pipeline landed since a frame drew a placeholder.
    pub(crate) fn landed(&self) -> bool {
        self.state.load(Ordering::Acquire) == LANDING_LANDED
    }

    pub(crate) fn has_wake(&self) -> bool {
        self.wake.get().is_some()
    }

    pub(super) fn after_build(&self) {
        self.complete(1);
    }

    // A panic ended the build.
    pub(super) fn after_lost_build(&self) {
        self.lost.fetch_add(1, Ordering::SeqCst);
        self.complete(1);
    }

    pub(super) fn abandon_without_wake(&self, count: usize) -> bool {
        count > 0 && self.complete_inner(count as u64, BarrierRelease::Force)
    }

    pub(super) fn notify_wake(&self) {
        if let Some(wake) = self.wake.get() {
            wake();
        }
    }

    fn complete_inner(&self, count: u64, release: BarrierRelease) -> bool {
        let built = self.built.fetch_add(count, Ordering::SeqCst) + count;
        #[cfg(feature = "test-support")]
        super::CompileHoldPoint::Landing.wait();
        if self.barrier_active.load(Ordering::SeqCst) {
            let guard = self
                .barrier
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(barrier) = guard.as_ref() {
                let nothing_in_flight = self.queued.load(Ordering::SeqCst) == built;
                if release == BarrierRelease::WhenSatisfied
                    && !nothing_in_flight
                    && !barrier.is_satisfied()
                {
                    return false;
                }
                self.release(guard);
            }
        }
        self.state
            .try_update(Ordering::SeqCst, Ordering::Acquire, |state| {
                matches!(state, LANDING_AWAITING | LANDING_NONE_LEFT).then_some(LANDING_LANDED)
            })
            .is_ok()
    }

    pub(super) fn complete(&self, count: u64) {
        if self.complete_inner(count, BarrierRelease::WhenSatisfied) {
            self.notify_wake();
        }
    }
}
