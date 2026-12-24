use std::sync::{
    Mutex, MutexGuard, OnceLock,
    atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering},
};

const LANDING_IDLE: u8 = 0;
const LANDING_AWAITING: u8 = 1;
const LANDING_LANDED: u8 = 2;
// Awaiting, with no build left: a panic ended the one the frame waits for.
const LANDING_NONE_LEFT: u8 = 3;

const HOLD_NONE: u8 = 0;
const HOLD_SLOTS: u8 = 1;
const HOLD_EFFECTS: u8 = 2;

use super::BarrierUpdate;

#[derive(Clone, Copy, PartialEq, Eq)]
enum BarrierRelease {
    WhenSatisfied,
    Force,
}

struct SceneSwapBarrier {
    deps: Vec<crate::pending_pipelines::PendingPipeline>,
    // The sorted unique `PendingPipeline::held_slot` of `deps`, held back
    // until every pipeline in the scene's batch is ready.
    held_slots: Vec<usize>,
    live_epoch: u64,
}

impl SceneSwapBarrier {
    fn is_satisfied(&self) -> bool {
        self.deps.is_empty()
            || self.deps.iter().any(|dep| dep.cancelled(self.live_epoch))
            || self
                .deps
                .iter()
                .all(crate::pending_pipelines::PendingPipeline::pipeline_landed)
    }

    fn has_landed(&self) -> bool {
        self.deps
            .iter()
            .any(crate::pending_pipelines::PendingPipeline::pipeline_landed)
    }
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
    hold_mode: AtomicU8,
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
        self.hold_mode.store(HOLD_EFFECTS, Ordering::SeqCst);
    }

    pub(crate) fn holding_effects(&self) -> bool {
        self.hold_mode.load(Ordering::Acquire) == HOLD_EFFECTS
    }

    #[inline]
    pub(crate) fn holds_slots(&self) -> bool {
        self.hold_mode.load(Ordering::Acquire) != HOLD_NONE
    }

    pub(crate) fn holds_slot(&self, slot_addr: usize) -> bool {
        match self.hold_mode.load(Ordering::Acquire) {
            HOLD_NONE => false,
            HOLD_SLOTS | HOLD_EFFECTS => self
                .barrier
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .as_ref()
                .is_some_and(|b| b.held_slots.binary_search(&slot_addr).is_ok()),
            _ => false,
        }
    }

    // Lets no landing wake the host or age kept pixels until every compiling
    // pipeline in `deps` finishes (or cancels / drains), then counts them as
    // one. Draws `deps` left out wait for that too and appear together; draws
    // that stood in take their own pipeline in the first frame that finds it.
    pub(crate) fn await_barrier(
        &self,
        mut deps: Vec<crate::pending_pipelines::PendingPipeline>,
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
        let mut held_slots: Vec<usize> = deps
            .iter()
            .filter_map(crate::pending_pipelines::PendingPipeline::held_slot)
            .collect();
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
        self.hold_mode.store(next_hold, Ordering::SeqCst);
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
        self.hold_mode.store(HOLD_NONE, Ordering::SeqCst);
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
            || self.hold_mode.load(Ordering::Acquire) != HOLD_NONE
        {
            *self
                .barrier
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
            self.hold_mode.store(HOLD_NONE, Ordering::SeqCst);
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
