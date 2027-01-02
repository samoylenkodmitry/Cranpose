use std::sync::{
    Arc, Condvar, Mutex, MutexGuard, PoisonError, Weak,
    atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
};

use super::{
    CompileLane, FinishInFlight, Job, Landing, QueueState, Queues, Release, WorkerRole,
    heap_release::{release_heap, releases_heap},
    note_jobs_queued, note_jobs_skipped,
};
use crate::{
    fast_cores::{FramePriority, JobPriority},
    pipeline_persist::DormantWatcher,
};

// How long the last handle waits for a lane to finish the pipeline it is
// building. Exiting while a thread is inside a driver compile can crash driver
// teardown (#859), so a dropped compiler lets active builds finish up to this
// cap instead of blocking indefinitely on a slow driver.
const LANE_FINISH_WAIT: web_time::Duration = web_time::Duration::from_secs(5);

// The frames in a row that end with no compile queued or running before the
// idle threads let go: a warm-up thread (or a primary worker that never ran
// a demanded job, as on an empty launch) exits to release its stack and
// allocator caches, and the primary drops the parsed shader modules. The
// primary that built a demanded pipeline stays warm, so later compiles spawn
// nothing. 300 frames take 5 s at 60 Hz. A count of frames puts the release
// on the same frame at any speed or load of the device. At rest no frames
// come, and the shell's trim asks for the release instead
// (`PipelineCompiler::release_when_idle`).
const RELEASE_AFTER_IDLE_FRAMES: u32 = 300;
pub(super) const INITIAL_WARM_UPS: usize = 4;
pub(super) const SLOW_COMPILE_EXPAND: web_time::Duration = web_time::Duration::from_millis(75);

// Live compiler pools whose first worker can activate dormant persistence
// watchers off-frame. Lock order is always `ACTIVE_POOLS` before `Pool::queues`.
static ACTIVE_POOLS: Mutex<Vec<Weak<Pool>>> = Mutex::new(Vec::new());

fn register_active_pool(pool: &Arc<Pool>) {
    let weak = Arc::downgrade(pool);
    let mut pools = ACTIVE_POOLS.lock().unwrap_or_else(PoisonError::into_inner);
    pools.retain(|entry| entry.strong_count() > 0);
    if !pools.iter().any(|entry| Weak::ptr_eq(entry, &weak)) {
        pools.push(weak);
    }
}

fn for_each_active_pool(mut visit: impl FnMut(&Arc<Pool>)) {
    ACTIVE_POOLS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .retain(|entry| {
            let Some(pool) = entry.upgrade() else {
                return false;
            };
            visit(&pool);
            true
        });
}

#[cfg(feature = "test-support")]
#[doc(hidden)]
pub fn background_compile_threads() -> usize {
    let mut threads = 0;
    for_each_active_pool(|pool| {
        let queues = pool.queues();
        threads += usize::from(queues.primary_alive) + queues.warm_up_alive;
    });
    threads
}

// Wakes a live off-frame worker to activate dormant persistence watchers.
// Returns `false` when no compiler worker is currently running.
pub(crate) fn wake_worker_for_persist() -> bool {
    let mut target = None;
    for_each_active_pool(|pool| {
        if target.is_none() && pool.mark_persist_if_alive() {
            target = Some(Arc::clone(pool));
        }
    });
    if let Some(pool) = target {
        pool.queued.notify_all();
        true
    } else {
        false
    }
}

pub(crate) fn clear_parsed_shaders_if_all_idle() {
    let mut all_idle = true;
    for_each_active_pool(|pool| {
        if all_idle {
            let q = pool.queues();
            all_idle = q.active_jobs == 0 && q.stand_ins_pending == 0 && !q.has_any_job();
        }
    });
    if all_idle {
        crate::shared_shader::clear_parsed_cache();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CallContext {
    OffFrame,
    InFrame,
}

impl CallContext {
    pub(super) fn current() -> Self {
        if in_background_frame() {
            Self::InFrame
        } else {
            Self::OffFrame
        }
    }
}

pub(super) fn in_background_frame() -> bool {
    crate::thread_state::with(|state| state.background_frame.get())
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
pub(super) enum CallerWake {
    None,
    Notify,
    SpawnFirst,
    SpawnPlan(SpawnPlan),
}

enum NextStep {
    Service,
    Run(Job, FramePriority),
    Exit,
}

pub(super) struct Pool {
    queues: Mutex<Queues>,
    pub(super) queued: Condvar,
    done: Condvar,
    pub(super) spread: AtomicBool,
    // Packed `(failure_epoch << 1) | u64::from(degraded)`. `failure_epoch`
    // increments when spawning the first/sole worker fails and queued jobs are
    // abandoned; `degraded` clears once a later off-frame launch succeeds.
    epoch_state: AtomicU64,
    live_workers: AtomicBool,
    start_pending: AtomicBool,
    has_later: AtomicBool,
    pub(super) max_warm_ups: usize,
    expanded_warm_ups: AtomicBool,
    started_warm_ups: AtomicU32,
    pub(super) landing: Arc<Landing>,
    // The frames in a row that ended with no compile queued or running. The
    // render thread counts them; a worker that takes a job starts them over.
    idle_frames: AtomicU32,
}

impl Pool {
    pub(super) fn new(max_warm_ups: usize) -> Self {
        Self {
            queues: Mutex::default(),
            queued: Condvar::new(),
            done: Condvar::new(),
            spread: AtomicBool::new(false),
            epoch_state: AtomicU64::new(0),
            live_workers: AtomicBool::new(false),
            start_pending: AtomicBool::new(false),
            has_later: AtomicBool::new(false),
            max_warm_ups,
            expanded_warm_ups: AtomicBool::new(false),
            started_warm_ups: AtomicU32::new(0),
            landing: Arc::default(),
            idle_frames: AtomicU32::new(0),
        }
    }

    #[inline]
    pub(super) fn live_epoch(&self) -> u64 {
        (self.epoch_state.load(Ordering::Acquire) >> 1).saturating_add(1)
    }

    #[inline]
    pub(super) fn queue_state(&self, queued_epoch: u64) -> QueueState {
        let state = self.epoch_state.load(Ordering::Acquire);
        let failure_epoch = state >> 1;
        let degraded = (state & 1) != 0;
        let live_epoch = failure_epoch.saturating_add(1);
        if queued_epoch == live_epoch {
            QueueState::InFlight
        } else if queued_epoch > 0 && degraded {
            QueueState::BuildInline
        } else {
            QueueState::Enqueue
        }
    }

    #[inline]
    pub(super) fn is_in_flight(&self, queued_epoch: u64) -> bool {
        let failure_epoch = self.epoch_state.load(Ordering::Acquire) >> 1;
        queued_epoch == failure_epoch.saturating_add(1)
    }

    #[inline]
    pub(super) fn has_live_worker(&self) -> bool {
        self.live_workers.load(Ordering::Acquire)
    }

    #[inline]
    pub(super) fn has_start_pending(&self) -> bool {
        self.start_pending.load(Ordering::Acquire)
    }

    fn sync_flags(&self, queues: &Queues) {
        self.live_workers.store(
            queues.primary_alive || queues.warm_up_alive > 0,
            Ordering::Release,
        );
        self.start_pending
            .store(queues.start_pending, Ordering::Release);
        self.has_later
            .store(!queues.later.is_empty(), Ordering::Release);
    }

    pub(super) fn warm_up_limit(&self) -> usize {
        if self.expanded_warm_ups.load(Ordering::Acquire) {
            self.max_warm_ups
        } else {
            self.max_warm_ups.min(INITIAL_WARM_UPS)
        }
    }

    fn expand_warm_ups(&self) {
        if !self.expanded_warm_ups.swap(true, Ordering::AcqRel) {
            let mut queues = self.queues();
            if queues.has_any_job() {
                queues.spawn_dirty = true;
            }
        }
    }

    fn primary_role(&self) -> WorkerRole {
        if self.max_warm_ups == 0 {
            WorkerRole::Single
        } else {
            WorkerRole::DemandedOnly
        }
    }

    fn is_primary(role: WorkerRole) -> bool {
        matches!(role, WorkerRole::DemandedOnly | WorkerRole::Single)
    }

    pub(super) fn queues(&self) -> MutexGuard<'_, Queues> {
        self.queues.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn mark_persist_if_alive(&self) -> bool {
        let mut queues = self.queues();
        if !queues.closed && (queues.primary_alive || queues.warm_up_alive > 0) {
            queues.persist_pending = true;
            true
        } else {
            false
        }
    }

    fn stand_in_landed(&self) {
        let notify = {
            let mut queues = self.queues();
            queues.stand_ins_pending = queues.stand_ins_pending.saturating_sub(1);
            let active = queues.stand_ins_pending == 0
                && !queues.closed
                && (queues.primary_alive || queues.warm_up_alive > 0);
            if active {
                queues.spawn_dirty = true;
            }
            drop(queues);
            active
        };
        if notify {
            self.queued.notify_all();
        }
    }

    // Counts a frame that ends with no compile queued or running; the
    // `RELEASE_AFTER_IDLE_FRAMES`th in a row asks the idle threads to let go.
    #[inline]
    pub(super) fn note_frame(&self) {
        if self.idle_frames.load(Ordering::Relaxed) >= RELEASE_AFTER_IDLE_FRAMES {
            return;
        }
        if self.landing.in_flight() {
            self.idle_frames.store(0, Ordering::Relaxed);
        } else if self.idle_frames.fetch_add(1, Ordering::Relaxed) + 1 == RELEASE_AFTER_IDLE_FRAMES
            && self.release_when_idle()
        {
            crate::thread_state::note_frame_needs_start();
        }
    }

    // Asks the threads to let go once no job is left: see
    // `RELEASE_AFTER_IDLE_FRAMES`. A job queued after it takes the ask back.
    // Returns whether a thread has to start for it: a start whose pipelines
    // all came from a cache has none left to release the heap.
    #[cold]
    pub(super) fn release_when_idle(&self) -> bool {
        let mut queues = self.queues();
        if queues.closed || queues.release != Release::Unasked {
            return false;
        }
        let alive = queues.primary_alive || queues.warm_up_alive > 0;
        let starts = !alive && releases_heap();
        queues.release = if alive || starts {
            Release::Asked
        } else {
            Release::Done
        };
        queues.start_pending |= starts;
        self.sync_flags(&queues);
        drop(queues);
        self.queued.notify_all();
        starts
    }

    pub(super) fn finish_job(&self) {
        let mut queues = self.queues();
        queues.active_jobs = queues.active_jobs.saturating_sub(1);
        if queues.active_jobs == 0 && !queues.has_any_job() {
            self.done.notify_all();
        }
    }

    pub(super) fn wait_until_idle(&self, timeout: std::time::Duration) -> bool {
        let deadline = web_time::Instant::now() + timeout;
        let mut queues = self.queues();
        loop {
            let idle = queues.active_jobs == 0 && !queues.has_any_job();
            let worker_alive = queues.primary_alive || queues.warm_up_alive > 0;
            if queues.closed || idle || (queues.active_jobs == 0 && !worker_alive) {
                return idle;
            }
            let left = deadline.saturating_duration_since(web_time::Instant::now());
            if left.is_zero() {
                return false;
            }
            let (next, wait) = self
                .done
                .wait_timeout(queues, left)
                .unwrap_or_else(PoisonError::into_inner);
            queues = next;
            if wait.timed_out() {
                return queues.active_jobs == 0 && !queues.has_any_job();
            }
        }
    }

    fn mark_worker_exited(&self, queues: &mut Queues, role: WorkerRole) {
        match role {
            WorkerRole::DemandedOnly | WorkerRole::Single => {
                queues.primary_alive = false;
                queues.primary_busy = false;
            }
            WorkerRole::WarmUp => {
                queues.warm_up_alive = queues.warm_up_alive.saturating_sub(1);
            }
        }
        self.sync_flags(queues);
        if !queues.primary_alive && queues.warm_up_alive == 0 {
            self.done.notify_all();
        }
    }

    fn decide_wake(&self, queues: &mut Queues, context: CallContext) -> CallerWake {
        if queues.closed {
            queues.start_pending = false;
            self.sync_flags(queues);
            return CallerWake::None;
        }
        let any_alive = queues.primary_alive || queues.warm_up_alive > 0;
        if context == CallContext::InFrame {
            if any_alive {
                return CallerWake::Notify;
            }
            if queues.has_any_job() {
                queues.start_pending = true;
                self.start_pending.store(true, Ordering::Release);
                crate::thread_state::note_frame_needs_start();
            }
            return CallerWake::None;
        }
        if !any_alive {
            if !queues.has_work() {
                queues.start_pending = false;
                self.sync_flags(queues);
                return CallerWake::None;
            }
            queues.primary_alive = true;
            queues.primary_busy = false;
            queues.primary_fallback = false;
            queues.start_pending = false;
            queues.spawn_dirty = true;
            self.sync_flags(queues);
            return CallerWake::SpawnFirst;
        }
        if (!queues.primary_alive || queues.primary_busy) && queues.idle_warm_ups == 0 {
            let plan = self.plan_workers(queues);
            if !plan.is_empty() {
                queues.spawn_dirty = false;
                return CallerWake::SpawnPlan(plan);
            }
        }
        CallerWake::Notify
    }

    // Starts the sole first worker off-frame when queued jobs wait with no live
    // worker. Returns whether a live compiler worker owns further spawning and
    // persistence after this call.
    pub(super) fn start_pending_off_frame(self: &Arc<Self>) -> bool {
        debug_assert!(
            !in_background_frame(),
            "start_pending_off_frame must run outside rendering"
        );
        let wake = {
            let mut queues = self.queues();
            if queues.closed {
                queues.start_pending = false;
                self.sync_flags(&queues);
                drop(queues);
                return false;
            }
            if queues.primary_alive || queues.warm_up_alive > 0 {
                queues.start_pending = false;
                if queues.has_any_job() {
                    queues.spawn_dirty = true;
                }
                self.sync_flags(&queues);
                drop(queues);
                self.queued.notify_all();
                return true;
            }
            if !queues.has_work() {
                queues.start_pending = false;
                self.sync_flags(&queues);
                drop(queues);
                return false;
            }
            queues.primary_alive = true;
            queues.primary_busy = false;
            queues.primary_fallback = false;
            queues.start_pending = false;
            queues.spawn_dirty = true;
            self.sync_flags(&queues);
            drop(queues);
            CallerWake::SpawnFirst
        };
        self.wake(wake);
        self.has_live_worker()
    }

    // Waits for the next job or off-frame maintenance step. Marks the worker
    // exited under the same lock acquisition before returning `Exit` so callers
    // never observe a dying worker as alive.
    fn take(&self, role: WorkerRole) -> NextStep {
        let mut queues = self.queues();
        let mut cleared = false;
        let is_primary = Self::is_primary(role);
        loop {
            if is_primary {
                queues.primary_busy = false;
            }
            if queues.closed {
                self.mark_worker_exited(&mut queues, role);
                drop(queues);
                return NextStep::Exit;
            }
            if queues.spawn_dirty || queues.persist_pending {
                drop(queues);
                return NextStep::Service;
            }
            if let Some(job) = queues.stand_ins.pop_front() {
                if is_primary {
                    queues.primary_busy = true;
                }
                queues.active_jobs += 1;
                drop(queues);
                self.idle_frames.store(0, Ordering::Relaxed);
                // The first frame shows once these are there, and later ones draw
                // with them while other pipelines compile.
                return NextStep::Run(job, FramePriority::Equal);
            }
            if queues.stand_ins_pending == 0 {
                let demanded_before = queues.demanded.len();
                if let Some(job) = queues.next(role, self.spread.load(Ordering::Acquire)) {
                    if is_primary {
                        queues.primary_busy = true;
                        queues.ran_demanded |= queues.demanded.len() < demanded_before;
                    }
                    queues.active_jobs += 1;
                    drop(queues);
                    self.idle_frames.store(0, Ordering::Relaxed);
                    return NextStep::Run(job, FramePriority::Behind);
                }
            }
            if queues.release != Release::Unasked {
                // A primary that never ran a demanded job goes once every
                // warm-up thread waits idle or went.
                if role == WorkerRole::WarmUp
                    || (!queues.ran_demanded && queues.idle_warm_ups == queues.warm_up_alive)
                {
                    self.mark_worker_exited(&mut queues, role);
                    let releases_heap = queues.takes_heap_release();
                    drop(queues);
                    self.queued.notify_all();
                    clear_parsed_shaders_if_all_idle();
                    if releases_heap {
                        release_heap();
                    }
                    return NextStep::Exit;
                }
                if !cleared && crate::shared_shader::has_parsed_cache() {
                    cleared = true;
                    drop(queues);
                    clear_parsed_shaders_if_all_idle();
                    queues = self.queues();
                    continue;
                }
                if queues.takes_heap_release() {
                    drop(queues);
                    release_heap();
                    queues = self.queues();
                    continue;
                }
            }
            queues.idle_warm_ups += usize::from(role == WorkerRole::WarmUp);
            queues = self
                .queued
                .wait(queues)
                .unwrap_or_else(PoisonError::into_inner);
            queues.idle_warm_ups -= usize::from(role == WorkerRole::WarmUp);
        }
    }

    fn needed_workers(&self, queues: &Queues) -> SpawnPlan {
        if queues.closed {
            return SpawnPlan::default();
        }
        let spread = self.spread.load(Ordering::Acquire);
        let mut plan = SpawnPlan::default();
        let needs_primary = if self.max_warm_ups == 0 {
            queues.has_any_job()
        } else {
            !queues.stand_ins.is_empty() || !queues.demanded.is_empty()
        };
        if needs_primary && !queues.primary_alive {
            plan.primary = true;
        }
        let limit = self.warm_up_limit();
        if limit > 0 && queues.warm_up_alive < limit {
            let primary_takes = usize::from(
                queues.primary_alive
                    && !queues.primary_busy
                    && (!queues.stand_ins.is_empty()
                        || (queues.stand_ins_pending == 0
                            && spread
                            && !queues.demanded.is_empty())),
            );
            let eligible = (queues.stand_ins.len()
                + if queues.stand_ins_pending == 0 {
                    queues.warm_up.len() + if spread { queues.demanded.len() } else { 0 }
                } else {
                    0
                })
            .saturating_sub(primary_takes);
            plan.warm_ups = eligible
                .saturating_sub(queues.idle_warm_ups)
                .min(limit - queues.warm_up_alive);
        }
        plan
    }

    // Reserves slots for the workers current queued demand needs without
    // calling `std::thread::Builder::spawn` under the queue mutex.
    fn plan_workers(&self, queues: &mut Queues) -> SpawnPlan {
        let plan = self.needed_workers(queues);
        if plan.primary {
            queues.primary_alive = true;
            queues.primary_busy = false;
            queues.primary_fallback = false;
        }
        if plan.warm_ups > 0 {
            queues.warm_up_alive += plan.warm_ups;
            queues.warm_up_fallback = false;
        }
        self.sync_flags(queues);
        plan
    }

    fn service_off_frame(
        self: &Arc<Self>,
        role: WorkerRole,
        persist_scratch: &mut Vec<Weak<DormantWatcher>>,
    ) {
        let (plan, do_persist) = {
            let mut queues = self.queues();
            if Self::is_primary(role) {
                queues.primary_busy = false;
            }
            if queues.closed {
                return;
            }
            let check_spawn = std::mem::replace(&mut queues.spawn_dirty, false);
            let plan = if check_spawn {
                self.plan_workers(&mut queues)
            } else {
                SpawnPlan::default()
            };
            let do_persist = std::mem::replace(&mut queues.persist_pending, false)
                || crate::pipeline_persist::has_dirty_dormant();
            drop(queues);
            (plan, do_persist)
        };
        if !plan.is_empty() {
            self.spawn_planned(plan);
        }
        if do_persist {
            crate::pipeline_persist::activate_dormant_with_scratch(persist_scratch);
        }
    }

    fn spawn_planned(self: &Arc<Self>, plan: SpawnPlan) {
        let mut failed = SpawnPlan::default();
        if plan.primary
            && let Err(error) = spawn_worker_thread("cranpose-pipelines", self.primary_role(), self)
        {
            failed.primary = true;
            log::error!("[gpu-pipeline] background compiler failed to spawn: {error}");
        }
        for index in 0..plan.warm_ups {
            // A name of its own tells its driver's threads from those of the others.
            let number = self.started_warm_ups.fetch_add(1, Ordering::Relaxed) % 10;
            let name = format!("cranpose-warm-{number}");
            if let Err(error) = spawn_worker_thread(&name, WorkerRole::WarmUp, self) {
                failed.warm_ups = plan.warm_ups - index;
                log::error!("[gpu-pipeline] warm-up compiler failed to spawn: {error}");
                break;
            }
        }
        if failed.is_empty() {
            self.queued.notify_all();
            return;
        }
        self.rollback_failed_spawns(failed);
    }

    fn rollback_failed_spawns(&self, failed: SpawnPlan) {
        let (wake_survivors, dropped_count, wake_host, skipped) = {
            let mut queues = self.queues();
            if failed.primary {
                queues.primary_alive = false;
                queues.primary_busy = false;
            }
            if failed.warm_ups > 0 {
                queues.warm_up_alive = queues.warm_up_alive.saturating_sub(failed.warm_ups);
            }
            let outcome = if !queues.primary_alive && queues.warm_up_alive == 0 {
                let mut state = self.epoch_state.load(Ordering::Acquire);
                loop {
                    let next = ((state >> 1).saturating_add(1) << 1) | 1;
                    match self.epoch_state.compare_exchange_weak(
                        state,
                        next,
                        Ordering::AcqRel,
                        Ordering::Acquire,
                    ) {
                        Ok(_) => break,
                        Err(actual) => state = actual,
                    }
                }
                let (count, skipped, skipped_later) = queues.clear_pending();
                self.sync_flags(&queues);
                let wake_host = self.landing.abandon_without_wake(count);
                self.done.notify_all();
                (false, count, wake_host, Some((skipped, skipped_later)))
            } else {
                if failed.primary && !queues.primary_alive {
                    queues.primary_fallback = true;
                }
                if failed.warm_ups > 0 && queues.warm_up_alive == 0 {
                    queues.warm_up_fallback = true;
                }
                self.sync_flags(&queues);
                (true, 0, false, None)
            };
            drop(queues);
            outcome
        };
        drop(skipped);
        if dropped_count > 0 {
            note_jobs_skipped(dropped_count);
        }
        if wake_host {
            self.landing.notify_wake();
        }
        if wake_survivors {
            self.queued.notify_all();
        }
    }

    fn spawn_first_worker(self: &Arc<Self>) {
        let state_before = self.epoch_state.load(Ordering::Acquire);
        match spawn_worker_thread("cranpose-pipelines", self.primary_role(), self) {
            Ok(()) => {
                if state_before & 1 != 0 {
                    let cleared = self.epoch_state.compare_exchange(
                        state_before,
                        state_before & !1,
                        Ordering::AcqRel,
                        Ordering::Acquire,
                    );
                    let _: Option<u64> = cleared.ok();
                }
                self.queued.notify_all();
            }
            Err(error) => {
                log::error!("[gpu-pipeline] first background compiler failed to spawn: {error}");
                self.rollback_failed_spawns(SpawnPlan {
                    primary: true,
                    warm_ups: 0,
                });
            }
        }
    }

    pub(super) fn enqueue_job(
        self: &Arc<Self>,
        context: CallContext,
        lane: CompileLane,
        job: Job,
    ) -> u64 {
        let (epoch, wake, dropped_job) = {
            let mut queues = self.queues();
            if queues.closed {
                drop(queues);
                (0, CallerWake::None, Some(job))
            } else if lane == CompileLane::Later {
                queues.later.push(job);
                self.has_later.store(true, Ordering::Release);
                let epoch = self.live_epoch();
                drop(queues);
                (epoch, CallerWake::None, None)
            } else {
                self.landing.queued.fetch_add(1, Ordering::AcqRel);
                note_jobs_queued(1);
                if lane == CompileLane::StandIn {
                    queues.stand_ins_pending += 1;
                }
                queues.push(lane, job);
                queues.spawn_dirty = true;
                let epoch = self.live_epoch();
                let wake = self.decide_wake(&mut queues, context);
                drop(queues);
                (epoch, wake, None)
            }
        };
        drop(dropped_job);
        self.wake(wake);
        epoch
    }

    pub(super) fn flush_later(self: &Arc<Self>, context: CallContext) {
        if !self.has_later.load(Ordering::Acquire) {
            return;
        }
        let wake = {
            let mut queues = self.queues();
            if queues.closed || queues.later.is_empty() {
                self.has_later.store(false, Ordering::Release);
                drop(queues);
                return;
            }
            let count = queues.later.len();
            self.landing
                .queued
                .fetch_add(count as u64, Ordering::AcqRel);
            note_jobs_queued(count);
            let mut later = std::mem::take(&mut queues.later);
            queues.warm_up.extend(later.drain(..));
            queues.later = later;
            queues.release = Release::Unasked;
            self.has_later.store(false, Ordering::Release);
            queues.spawn_dirty = true;
            let wake = self.decide_wake(&mut queues, context);
            drop(queues);
            wake
        };
        self.wake(wake);
    }

    pub(super) fn update(
        &self,
        context: CallContext,
        update: impl FnOnce(&mut Queues),
    ) -> CallerWake {
        let mut queues = self.queues();
        update(&mut queues);
        if !queues.closed {
            queues.spawn_dirty = true;
        }
        let wake = self.decide_wake(&mut queues, context);
        drop(queues);
        wake
    }

    pub(super) fn wake(self: &Arc<Self>, wake: CallerWake) {
        match wake {
            CallerWake::None => {}
            CallerWake::Notify => self.queued.notify_all(),
            CallerWake::SpawnFirst => self.spawn_first_worker(),
            CallerWake::SpawnPlan(plan) => self.spawn_planned(plan),
        }
    }

    pub(super) fn update_and_wake(
        self: &Arc<Self>,
        context: CallContext,
        update: impl FnOnce(&mut Queues),
    ) {
        let wake = self.update(context, update);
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
                if !queues.closed {
                    queues.spawn_dirty = true;
                }
                let wake = self.pool.decide_wake(&mut queues, CallContext::OffFrame);
                drop(queues);
                wake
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
}

impl Drop for Workers {
    fn drop(&mut self) {
        let (skipped_queued, skipped, skipped_later) = {
            let mut queues = self.pool.queues();
            queues.closed = true;
            let (count, pending, later) = queues.clear_pending();
            self.pool.sync_flags(&queues);
            drop(queues);
            (count, pending, later)
        };
        drop((skipped, skipped_later));
        note_jobs_skipped(skipped_queued);
        self.pool.queued.notify_all();
        self.pool.done.notify_all();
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

pub(crate) fn spawn_named_thread_with_stack(
    name: &str,
    stack_size: Option<usize>,
    body: impl FnOnce() + Send + 'static,
) -> std::io::Result<std::thread::JoinHandle<()>> {
    debug_assert!(
        !in_background_frame(),
        "thread {name} must never spawn during rendering"
    );
    #[cfg(feature = "test-support")]
    if super::spawn_failure::should_fail_spawn() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::WouldBlock,
            "injected worker spawn failure",
        ));
    }
    let mut builder = std::thread::Builder::new().name(name.into());
    if let Some(bytes) = stack_size {
        builder = builder.stack_size(bytes);
    }
    builder.spawn(body)
}

fn spawn_named_thread(name: &str, body: impl FnOnce() + Send + 'static) -> std::io::Result<()> {
    spawn_named_thread_with_stack(name, None, body).map(drop)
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
        crate::fast_cores::use_every_core();
        let mut priority = JobPriority::of_current_thread();
        register_active_pool(&pool);
        let mut persist_scratch = Vec::new();
        loop {
            pool.service_off_frame(role, &mut persist_scratch);
            match pool.take(role) {
                NextStep::Service => {}
                NextStep::Run(job, needed) => {
                    priority.change_to(needed);
                    let started = (pool.max_warm_ups > INITIAL_WARM_UPS
                        && !pool.expanded_warm_ups.load(Ordering::Relaxed))
                    .then(web_time::Instant::now);
                    let mut in_flight = FinishInFlight {
                        pool: &pool,
                        built: false,
                    };
                    #[cfg(feature = "test-support")]
                    super::CompileHoldPoint::Build.wait();
                    crate::apple_pool::drain_after(job);
                    if started.is_some_and(|t| t.elapsed() >= SLOW_COMPILE_EXPAND) {
                        pool.expand_warm_ups();
                    }
                    in_flight.built = true;
                    pool.landing.after_build();
                }
                NextStep::Exit => break,
            }
        }
        exit.exited_cleanly = true;
    })
}
