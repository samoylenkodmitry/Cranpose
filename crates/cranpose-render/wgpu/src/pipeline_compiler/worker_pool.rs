use std::sync::{
    Arc, Condvar, Mutex, MutexGuard, PoisonError, Weak,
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

static SPAWNER_MISSING: AtomicBool = AtomicBool::new(false);
static SPAWNER: Spawner = Spawner::new();

struct SpawnerState {
    alive: bool,
    persist_pending: bool,
    pools: Vec<Weak<Pool>>,
}

struct Spawner {
    state: Mutex<SpawnerState>,
    wake: Condvar,
}

impl Spawner {
    const fn new() -> Self {
        Self {
            state: Mutex::new(SpawnerState {
                alive: false,
                persist_pending: false,
                pools: Vec::new(),
            }),
            wake: Condvar::new(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, SpawnerState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn ensure_started(&'static self) -> bool {
        {
            let mut state = self.lock();
            if state.alive {
                return true;
            }
            state.alive = true;
        }
        match spawn_named_thread("cranpose-spawner", || self.run()) {
            Ok(()) => {
                SPAWNER_MISSING.store(false, Ordering::Release);
                self.wake.notify_one();
                true
            }
            Err(error) => {
                self.lock().alive = false;
                SPAWNER_MISSING.store(true, Ordering::Release);
                log::error!("[gpu-pipeline] spawner thread failed to spawn: {error}");
                false
            }
        }
    }

    fn request_pool(&self, pool: &Arc<Pool>) {
        let should_wake = {
            let mut state = self.lock();
            state.pools.push(Arc::downgrade(pool));
            state.alive
        };
        if should_wake {
            self.wake.notify_one();
        }
    }

    fn request_persist(&self) {
        let should_wake = {
            let mut state = self.lock();
            state.persist_pending = true;
            state.alive
        };
        if should_wake {
            self.wake.notify_one();
        }
    }

    fn run(&self) {
        struct SpawnerExit<'a>(&'a Spawner);

        impl Drop for SpawnerExit<'_> {
            fn drop(&mut self) {
                self.0.lock().alive = false;
                SPAWNER_MISSING.store(true, Ordering::Release);
            }
        }

        let _exit = SpawnerExit(self);
        crate::render::mark_thread_off_frame();
        let mut pools = Vec::new();
        let mut persist_scratch = Vec::new();
        loop {
            let do_persist = {
                let mut state = self
                    .wake
                    .wait_while(self.lock(), |state| {
                        !state.persist_pending && state.pools.is_empty()
                    })
                    .unwrap_or_else(PoisonError::into_inner);
                pools.clear();
                std::mem::swap(&mut pools, &mut state.pools);
                std::mem::replace(&mut state.persist_pending, false)
            };
            for weak in pools.drain(..) {
                if let Some(pool) = weak.upgrade() {
                    pool.service_from_spawner();
                }
            }
            if do_persist {
                crate::pipeline_persist::activate_dormant_with_scratch(&mut persist_scratch);
            }
        }
    }

    fn drain_when_missing(&'static self) {
        if self.ensure_started() {
            return;
        }
        let mut pools = Vec::new();
        let do_persist = {
            let mut state = self.lock();
            if state.alive {
                return;
            }
            std::mem::swap(&mut pools, &mut state.pools);
            std::mem::replace(&mut state.persist_pending, false)
        };
        for weak in pools.drain(..) {
            if let Some(pool) = weak.upgrade() {
                pool.service_from_spawner();
            }
        }
        {
            let mut state = self.lock();
            if state.pools.is_empty() && pools.capacity() > state.pools.capacity() {
                std::mem::swap(&mut pools, &mut state.pools);
            }
        }
        if do_persist {
            let mut persist_scratch = Vec::new();
            crate::pipeline_persist::activate_dormant_with_scratch(&mut persist_scratch);
        }
    }
}

pub(crate) fn ensure_spawner_started() {
    let _: bool = SPAWNER.ensure_started();
}

pub(crate) fn request_persist_activation() {
    SPAWNER.request_persist();
}

#[inline]
pub(crate) fn recover_after_present() {
    if SPAWNER_MISSING.load(Ordering::Relaxed) {
        recover_spawner_cold();
    }
}

#[cold]
#[inline(never)]
fn recover_spawner_cold() {
    SPAWNER.drain_when_missing();
}

#[derive(Clone, Copy, Default)]
pub(super) struct SpawnPlan {
    primary: bool,
    warm_ups: usize,
}

impl SpawnPlan {
    fn is_empty(self) -> bool {
        !self.primary && self.warm_ups == 0
    }
}

#[derive(Clone, Copy)]
pub(super) struct WakePlan {
    workers: bool,
    spawner: bool,
}

enum FallbackAction {
    Done,
    WakeSurvivors,
    Drain,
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

    fn mark_spawn_needed(&self, queues: &mut Queues) -> bool {
        if queues.spawn_queued || self.needed_workers(queues).is_empty() {
            return false;
        }
        queues.spawn_queued = true;
        true
    }

    fn stand_in_landed(self: &Arc<Self>) {
        let wake = {
            let mut queues = self.queues();
            queues.stand_ins_pending -= 1;
            if queues.stand_ins_pending == 0 {
                WakePlan {
                    workers: queues.primary_alive || queues.warm_up_alive > 0,
                    spawner: self.mark_spawn_needed(&mut queues),
                }
            } else {
                WakePlan {
                    workers: false,
                    spawner: false,
                }
            }
        };
        self.wake(wake);
    }

    fn mark_worker_exited(&self, queues: &mut Queues, role: WorkerRole) {
        match role {
            WorkerRole::DemandedOnly | WorkerRole::Single => queues.primary_alive = false,
            WorkerRole::WarmUp => queues.warm_up_alive = queues.warm_up_alive.saturating_sub(1),
        }
        if !queues.primary_alive && queues.warm_up_alive == 0 && !queues.fallback_active {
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

    fn needed_workers(&self, queues: &Queues) -> SpawnPlan {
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
            plan.primary = true;
        }
        if self.max_warm_ups > 0 && queues.warm_up_alive < self.max_warm_ups {
            let eligible = queues.stand_ins.len()
                + if queues.stand_ins_pending == 0 {
                    queues.warm_up.len() + if spread { queues.demanded.len() } else { 0 }
                } else {
                    0
                };
            plan.warm_ups = eligible
                .saturating_sub(queues.idle_warm_ups)
                .min(self.max_warm_ups - queues.warm_up_alive);
        }
        plan
    }

    // Reserves slots for the workers current queued demand needs without
    // calling `std::thread::Builder::spawn` under the queue mutex.
    fn plan_workers(&self, queues: &mut Queues) -> SpawnPlan {
        let plan = self.needed_workers(queues);
        if plan.primary {
            queues.primary_alive = true;
            queues.primary_fallback = false;
        }
        if plan.warm_ups > 0 {
            queues.warm_up_alive += plan.warm_ups;
            queues.warm_up_fallback = false;
        }
        plan
    }

    fn service_from_spawner(self: &Arc<Self>) {
        let plan = {
            let mut queues = self.queues();
            queues.spawn_queued = false;
            let plan = self.plan_workers(&mut queues);
            drop(queues);
            plan
        };
        if plan.is_empty() {
            return;
        }
        let mut failed = SpawnPlan::default();
        if plan.primary
            && let Err(error) = spawn_worker_thread("cranpose-pipelines", self.primary_role(), self)
        {
            failed.primary = true;
            log::error!("[gpu-pipeline] background compiler failed to spawn: {error}");
        }
        for index in 0..plan.warm_ups {
            if let Err(error) = spawn_worker_thread("cranpose-warm-up", WorkerRole::WarmUp, self) {
                failed.warm_ups = plan.warm_ups - index;
                log::error!("[gpu-pipeline] warm-up compiler failed to spawn: {error}");
                break;
            }
        }
        if failed.is_empty() {
            self.queued.notify_all();
            return;
        }
        match self.rollback_failed_spawns(failed) {
            FallbackAction::Done => {}
            FallbackAction::WakeSurvivors => self.queued.notify_all(),
            FallbackAction::Drain => self.drain_fallback(),
        }
    }

    fn rollback_failed_spawns(&self, failed: SpawnPlan) -> FallbackAction {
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
            if queues.closed || queues.fallback_active {
                if !queues.fallback_active {
                    self.done.notify_all();
                }
                return FallbackAction::Done;
            }
            queues.fallback_active = true;
            return FallbackAction::Drain;
        }
        if failed.primary && !queues.primary_alive {
            queues.primary_fallback = true;
        }
        if failed.warm_ups > 0 && queues.warm_up_alive == 0 {
            queues.warm_up_fallback = true;
        }
        FallbackAction::WakeSurvivors
    }

    fn drain_fallback(&self) {
        struct FallbackExit<'a>(&'a Pool);

        impl Drop for FallbackExit<'_> {
            fn drop(&mut self) {
                let mut queues = self.0.queues();
                queues.fallback_active = false;
                if !queues.primary_alive && queues.warm_up_alive == 0 {
                    self.0.done.notify_all();
                }
            }
        }

        let _exit = FallbackExit(self);
        loop {
            let next = {
                let mut queues = self.queues();
                if queues.closed {
                    None
                } else {
                    queues.pop_any()
                }
            };
            let Some(job) = next else {
                return;
            };
            let _in_flight = FinishInFlight;
            crate::apple_pool::drain_after(job);
            self.landing.after_build();
        }
    }

    pub(super) fn update(&self, update: impl FnOnce(&mut Queues)) -> WakePlan {
        let mut queues = self.queues();
        update(&mut queues);
        WakePlan {
            workers: queues.primary_alive || queues.warm_up_alive > 0,
            spawner: self.mark_spawn_needed(&mut queues),
        }
    }

    pub(super) fn wake(self: &Arc<Self>, wake: WakePlan) {
        if wake.workers {
            self.queued.notify_all();
        }
        if wake.spawner {
            SPAWNER.request_pool(self);
        }
    }

    pub(super) fn update_and_wake(self: &Arc<Self>, update: impl FnOnce(&mut Queues)) {
        let wake = self.update(update);
        self.wake(wake);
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
            let wake = {
                let mut queues = self.pool.queues();
                self.pool.mark_worker_exited(&mut queues, self.role);
                WakePlan {
                    workers: queues.primary_alive || queues.warm_up_alive > 0,
                    spawner: self.pool.mark_spawn_needed(&mut queues),
                }
            };
            self.pool.wake(wake);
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
        while queues.primary_alive || queues.warm_up_alive > 0 || queues.fallback_active {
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
            if timeout.timed_out()
                && (queues.primary_alive || queues.warm_up_alive > 0 || queues.fallback_active)
            {
                log::warn!(
                    "[gpu-pipeline] a compile outlived its renderer by {LANE_FINISH_WAIT:?}"
                );
                break;
            }
        }
    }
}

fn spawn_named_thread(name: &str, body: impl FnOnce() + Send + 'static) -> std::io::Result<()> {
    #[cfg(feature = "test-support")]
    if FAIL_WORKER_SPAWNS.load(Ordering::Acquire) > 0 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::WouldBlock,
            "injected worker spawn failure",
        ));
    }
    std::thread::Builder::new()
        .name(name.into())
        .spawn(body)
        .map(drop)
}

fn spawn_worker_thread(name: &str, role: WorkerRole, pool: &Arc<Pool>) -> std::io::Result<()> {
    let pool = Arc::clone(pool);
    spawn_named_thread(name, move || {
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
}
