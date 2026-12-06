use std::sync::{
    Arc, Condvar, Mutex, MutexGuard, PoisonError,
    atomic::{AtomicBool, Ordering},
};

use super::{FinishInFlight, Job, Landing, Queues, WorkerRole, note_jobs_skipped};

// How long the last handle waits for a lane to finish the pipeline it is
// building. Exiting while a thread is inside a driver compile can crash driver
// teardown (#859), so a dropped compiler lets active builds finish up to this
// cap instead of blocking indefinitely on a slow driver.
const LANE_FINISH_WAIT: web_time::Duration = web_time::Duration::from_secs(5);

// How long an idle burst warm-up thread waits before exiting to release its
// stack and allocator caches. The primary worker stays warm once started so
// demanded compiles after idle avoid repeating thread creation.
const WORKER_IDLE_EXIT: web_time::Duration = web_time::Duration::from_secs(2);

#[cfg(feature = "test-support")]
static FAIL_WORKER_SPAWNS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Forces background pipeline compiler thread creation to fail while held,
/// returning `WouldBlock` so integration tests can verify recovery through
/// public renderer entry points.
#[cfg(feature = "test-support")]
pub struct WorkerSpawnFailureGuard {
    _private: (),
}

#[cfg(feature = "test-support")]
impl WorkerSpawnFailureGuard {
    /// Installs an active spawn failure override until this guard is dropped.
    pub fn install() -> Self {
        FAIL_WORKER_SPAWNS.fetch_add(1, Ordering::AcqRel);
        Self { _private: () }
    }
}

#[cfg(feature = "test-support")]
impl Drop for WorkerSpawnFailureGuard {
    fn drop(&mut self) {
        FAIL_WORKER_SPAWNS.fetch_sub(1, Ordering::AcqRel);
    }
}

#[derive(Clone, Copy, Default)]
pub(super) struct SpawnPlan {
    primary: bool,
    warm_ups: usize,
}

impl SpawnPlan {
    pub(super) fn is_empty(self) -> bool {
        !self.primary && self.warm_ups == 0
    }
}

pub(super) struct Pool {
    queues: Mutex<Queues>,
    pub(super) queued: Condvar,
    done: Condvar,
    pub(super) spread: AtomicBool,
    pub(super) max_warm_ups: usize,
    pub(super) landing: Arc<Landing>,
}

impl Pool {
    pub(super) fn new(max_warm_ups: usize) -> Self {
        Self {
            queues: Mutex::default(),
            queued: Condvar::new(),
            done: Condvar::new(),
            spread: AtomicBool::new(false),
            max_warm_ups,
            landing: Arc::default(),
        }
    }

    fn primary_role(&self) -> WorkerRole {
        if self.max_warm_ups == 0 {
            WorkerRole::Single
        } else {
            WorkerRole::DemandedOnly
        }
    }

    pub(super) fn queues(&self) -> MutexGuard<'_, Queues> {
        self.queues.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn stand_in_landed(self: &Arc<Self>) {
        let plan = {
            let mut queues = self.queues();
            queues.stand_ins_pending -= 1;
            if queues.stand_ins_pending == 0 {
                let plan = self.plan_workers(&mut queues);
                drop(queues);
                Some(plan)
            } else {
                drop(queues);
                None
            }
        };
        if let Some(plan) = plan {
            self.spawn_planned(plan);
            self.queued.notify_all();
        }
    }

    fn mark_worker_exited(&self, queues: &mut Queues, role: WorkerRole) {
        match role {
            WorkerRole::DemandedOnly | WorkerRole::Single => queues.primary_alive = false,
            WorkerRole::WarmUp => queues.warm_up_alive = queues.warm_up_alive.saturating_sub(1),
        }
        if !queues.primary_alive && queues.warm_up_alive == 0 {
            self.done.notify_all();
        }
    }

    // Waits for the next job a worker with `role` starts; `None` once the pool
    // is closed or a burst warm-up worker sat idle past `WORKER_IDLE_EXIT`.
    // Marks the worker exited under the same lock acquisition before returning
    // `None` so callers never observe a dying worker as alive.
    fn take(&self, role: WorkerRole) -> Option<Job> {
        let mut queues = self.queues();
        let mut waited_idle = false;
        loop {
            if queues.closed {
                self.mark_worker_exited(&mut queues, role);
                drop(queues);
                return None;
            }
            if let Some(job) = queues.stand_ins.pop_front() {
                drop(queues);
                return Some(job);
            }
            if queues.stand_ins_pending == 0
                && let Some(job) = queues.next(role, self.spread.load(Ordering::Acquire))
            {
                drop(queues);
                return Some(job);
            }
            if role == WorkerRole::WarmUp {
                if waited_idle {
                    self.mark_worker_exited(&mut queues, role);
                    drop(queues);
                    return None;
                }
                queues.idle_warm_ups += 1;
                let (next, timeout) = self
                    .queued
                    .wait_timeout(queues, WORKER_IDLE_EXIT)
                    .unwrap_or_else(PoisonError::into_inner);
                queues = next;
                waited_idle = timeout.timed_out();
                queues.idle_warm_ups -= 1;
            } else {
                queues = self
                    .queued
                    .wait(queues)
                    .unwrap_or_else(PoisonError::into_inner);
            }
        }
    }

    // Reserves slots for the workers current queued demand needs without
    // calling `std::thread::Builder::spawn` under the queue mutex.
    pub(super) fn plan_workers(&self, queues: &mut Queues) -> SpawnPlan {
        if queues.closed {
            return SpawnPlan::default();
        }
        let spread = self.spread.load(Ordering::Acquire);
        let mut plan = SpawnPlan::default();
        let needs_primary = if self.max_warm_ups == 0 {
            !queues.stand_ins.is_empty()
                || !queues.demanded.is_empty()
                || !queues.warm_up.is_empty()
        } else {
            !queues.stand_ins.is_empty() || !queues.demanded.is_empty()
        };
        if needs_primary && !queues.primary_alive {
            queues.primary_alive = true;
            queues.primary_fallback = false;
            plan.primary = true;
        }
        if self.max_warm_ups > 0 && queues.warm_up_alive < self.max_warm_ups {
            let eligible = queues.stand_ins.len()
                + if queues.stand_ins_pending == 0 {
                    queues.warm_up.len() + if spread { queues.demanded.len() } else { 0 }
                } else {
                    0
                };
            let to_spawn = eligible
                .saturating_sub(queues.idle_warm_ups)
                .min(self.max_warm_ups - queues.warm_up_alive);
            if to_spawn > 0 {
                queues.warm_up_alive += to_spawn;
                queues.warm_up_fallback = false;
                plan.warm_ups = to_spawn;
            }
        }
        plan
    }

    // Spawns reserved worker threads outside `self.queues`. On failure, lets
    // any surviving worker adopt the orphaned lane, or runs queued jobs inline
    // when zero workers are alive so no requested pipeline stays unbuilt.
    pub(super) fn spawn_planned(self: &Arc<Self>, plan: SpawnPlan) {
        if plan.is_empty() {
            return;
        }
        let mut failed = SpawnPlan::default();
        if plan.primary
            && let Err(error) = spawn_thread("cranpose-pipelines", self.primary_role(), self)
        {
            failed.primary = true;
            log::error!("[gpu-pipeline] background compiler failed to spawn: {error}");
        }
        for index in 0..plan.warm_ups {
            if let Err(error) = spawn_thread("cranpose-warm-up", WorkerRole::WarmUp, self) {
                failed.warm_ups = plan.warm_ups - index;
                log::error!("[gpu-pipeline] warm-up compiler failed to spawn: {error}");
                break;
            }
        }
        if failed.is_empty() {
            return;
        }
        let orphaned = self.rollback_failed_spawns(failed);
        if orphaned.is_empty() {
            self.queued.notify_all();
            return;
        }
        for job in orphaned {
            let _in_flight = FinishInFlight;
            crate::apple_pool::drain_after(job);
            self.landing.after_build();
        }
    }

    fn rollback_failed_spawns(&self, failed: SpawnPlan) -> Vec<Job> {
        let mut queues = self.queues();
        if failed.primary {
            queues.primary_alive = false;
        }
        if failed.warm_ups > 0 {
            queues.warm_up_alive = queues.warm_up_alive.saturating_sub(failed.warm_ups);
        }
        if !queues.primary_alive && queues.warm_up_alive == 0 {
            queues.primary_fallback = false;
            queues.warm_up_fallback = false;
            let mut jobs = Vec::with_capacity(
                queues.stand_ins.len() + queues.demanded.len() + queues.warm_up.len(),
            );
            jobs.extend(queues.stand_ins.drain(..));
            jobs.extend(queues.demanded.drain(..));
            jobs.extend(queues.warm_up.drain(..));
            self.done.notify_all();
            drop(queues);
            return jobs;
        }
        if failed.primary && !queues.primary_alive {
            queues.primary_fallback = true;
        }
        if failed.warm_ups > 0 && queues.warm_up_alive == 0 {
            queues.warm_up_fallback = true;
        }
        drop(queues);
        Vec::new()
    }

    pub(super) fn update_and_wake(self: &Arc<Self>, update: impl FnOnce(&mut Queues)) {
        let deferred = crate::thread_state::try_with(|state| {
            if !state.in_frame.get() {
                return false;
            }
            let mut flushes = state.deferred_compiler_flushes.borrow_mut();
            if !flushes
                .iter()
                .any(|existing| Arc::ptr_eq(&existing.0, self))
            {
                flushes.push(DeferredFlush(Arc::clone(self)));
            }
            drop(flushes);
            state.deferred_frame_work.set(true);
            true
        })
        .unwrap_or(false);
        let plan = {
            let mut queues = self.queues();
            update(&mut queues);
            let plan = if deferred {
                SpawnPlan::default()
            } else {
                self.plan_workers(&mut queues)
            };
            drop(queues);
            plan
        };
        self.spawn_planned(plan);
        self.queued.notify_all();
    }

    pub(super) fn flush_workers(self: &Arc<Self>) {
        let plan = {
            let mut queues = self.queues();
            let plan = self.plan_workers(&mut queues);
            drop(queues);
            plan
        };
        if !plan.is_empty() {
            self.spawn_planned(plan);
            self.queued.notify_all();
        }
    }
}

struct WorkerExit {
    pool: Arc<Pool>,
    role: WorkerRole,
    exited_cleanly: bool,
}

impl Drop for WorkerExit {
    fn drop(&mut self) {
        if !self.exited_cleanly {
            let plan = {
                let mut queues = self.pool.queues();
                self.pool.mark_worker_exited(&mut queues, self.role);
                let plan = self.pool.plan_workers(&mut queues);
                drop(queues);
                plan
            };
            self.pool.spawn_planned(plan);
            self.pool.queued.notify_all();
        }
    }
}

// Counts a stand-in landed when its job ends or is dropped unstarted, so a
// compile that panics does not hold the other threads.
pub(super) struct StandInLanded(pub(super) Arc<Pool>);

impl Drop for StandInLanded {
    fn drop(&mut self) {
        self.0.stand_in_landed();
    }
}

pub(super) struct Workers {
    pub(super) pool: Arc<Pool>,
    // Jobs on `CompileLane::Later` held while drawing; behind a mutex only so
    // the handle stays `Sync`.
    pub(super) later: Mutex<Vec<Job>>,
}

impl Drop for Workers {
    fn drop(&mut self) {
        let (skipped_queued, skipped) = {
            let mut queues = self.pool.queues();
            queues.closed = true;
            let skipped_queued =
                queues.stand_ins.len() + queues.demanded.len() + queues.warm_up.len();
            (
                skipped_queued,
                (
                    std::mem::take(&mut queues.stand_ins),
                    std::mem::take(&mut queues.demanded),
                    std::mem::take(&mut queues.warm_up),
                    std::mem::take(self.later.get_mut().unwrap_or_else(PoisonError::into_inner)),
                ),
            )
        };
        drop(skipped);
        note_jobs_skipped(skipped_queued);
        self.pool.queued.notify_all();
        let deadline = web_time::Instant::now() + LANE_FINISH_WAIT;
        let mut queues = self.pool.queues();
        while queues.primary_alive || queues.warm_up_alive > 0 {
            let left = deadline.saturating_duration_since(web_time::Instant::now());
            if left.is_zero() {
                log::warn!(
                    "[gpu-pipeline] a compile outlived its renderer by {LANE_FINISH_WAIT:?}"
                );
                break;
            }
            let (next, timeout) = self
                .pool
                .done
                .wait_timeout(queues, left)
                .unwrap_or_else(PoisonError::into_inner);
            queues = next;
            if timeout.timed_out() && (queues.primary_alive || queues.warm_up_alive > 0) {
                log::warn!(
                    "[gpu-pipeline] a compile outlived its renderer by {LANE_FINISH_WAIT:?}"
                );
                break;
            }
        }
    }
}

fn spawn_thread(name: &str, role: WorkerRole, pool: &Arc<Pool>) -> std::io::Result<()> {
    #[cfg(feature = "test-support")]
    if FAIL_WORKER_SPAWNS.load(Ordering::Acquire) > 0 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::WouldBlock,
            "injected worker spawn failure",
        ));
    }
    let pool = Arc::clone(pool);
    std::thread::Builder::new()
        .name(name.into())
        .spawn(move || {
            let mut exit = WorkerExit {
                pool: Arc::clone(&pool),
                role,
                exited_cleanly: false,
            };
            crate::render::mark_thread_off_frame();
            while let Some(job) = pool.take(role) {
                let _in_flight = FinishInFlight;
                crate::apple_pool::drain_after(job);
                pool.landing.after_build();
            }
            exit.exited_cleanly = true;
        })
        .map(drop)
}

pub(crate) struct DeferredFlush(Arc<Pool>);

pub(crate) struct FrameSpawnGuard {
    prev_in_frame: Option<bool>,
    builds_before: u64,
}

impl FrameSpawnGuard {
    #[inline]
    pub(super) fn enter() -> Self {
        let (builds_before, prev_in_frame) = crate::thread_state::with(|state| {
            (state.thread_builds.get(), state.in_frame.replace(true))
        });
        Self {
            prev_in_frame: Some(prev_in_frame),
            builds_before,
        }
    }

    #[inline]
    pub(super) fn finish(mut self) -> bool {
        let prev = self.prev_in_frame.take().unwrap_or(false);
        let (no_builds, deferred) = crate::thread_state::with(|state| {
            state.in_frame.set(prev);
            (
                state.thread_builds.get() == self.builds_before,
                !prev && state.deferred_frame_work.get(),
            )
        });
        if deferred {
            flush_deferred_frame_work();
        }
        no_builds
    }
}

impl Drop for FrameSpawnGuard {
    #[inline]
    fn drop(&mut self) {
        if let Some(prev) = self.prev_in_frame.take() {
            let deferred = crate::thread_state::try_with(|state| {
                state.in_frame.set(prev);
                !prev && state.deferred_frame_work.get()
            })
            .unwrap_or(false);
            if deferred {
                flush_deferred_frame_work();
            }
        }
    }
}

#[cold]
#[inline(never)]
fn flush_deferred_frame_work() {
    let (flushes, persist_dirty) = crate::thread_state::try_with(|state| {
        state.deferred_frame_work.set(false);
        let flushes = std::mem::take(&mut *state.deferred_compiler_flushes.borrow_mut());
        let persist_dirty = state.persist_dirty.replace(false);
        (flushes, persist_dirty)
    })
    .unwrap_or_default();
    for DeferredFlush(pool) in flushes {
        pool.flush_workers();
    }
    if persist_dirty {
        crate::pipeline_disk_cache::activate_dormant();
    }
}
