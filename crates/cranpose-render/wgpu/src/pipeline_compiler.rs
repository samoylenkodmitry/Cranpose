use std::collections::VecDeque;
#[cfg(not(target_arch = "wasm32"))]
use std::sync::{
    Arc, OnceLock,
    atomic::{AtomicU8, AtomicU64, Ordering},
};

#[cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
mod compile_hold;
#[cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
mod spawn_failure;
#[cfg(not(target_arch = "wasm32"))]
mod worker_pool;

#[cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
pub use compile_hold::CompileHoldGuard;
#[cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
pub use spawn_failure::WorkerSpawnFailureGuard;
#[cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
pub use worker_pool::background_compile_threads;
#[cfg(not(target_arch = "wasm32"))]
use worker_pool::{CallContext, Pool, StandInLanded, Workers};
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use worker_pool::{
    clear_parsed_shaders_if_all_idle, spawn_named_thread_with_stack, wake_worker_for_persist,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum QueueState {
    BuildInline,
    InFlight,
    Enqueue,
}

use crate::frame_packet::SceneMotion;

#[cfg(not(target_arch = "wasm32"))]
static JOBS_IN_FLIGHT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

#[cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
#[doc(hidden)]
pub fn background_compiles_in_flight() -> usize {
    JOBS_IN_FLIGHT.load(Ordering::Acquire)
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn has_background_compiles_in_flight() -> bool {
    JOBS_IN_FLIGHT.load(Ordering::Acquire) > 0
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn note_jobs_queued(count: usize) {
    if count > 0 && JOBS_IN_FLIGHT.fetch_add(count, Ordering::AcqRel) == 0 {
        crate::pipeline_persist::note_compile_state_changed();
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn note_jobs_skipped(count: usize) {
    if count > 0 && JOBS_IN_FLIGHT.fetch_sub(count, Ordering::AcqRel) == count {
        crate::pipeline_persist::note_compile_state_changed();
    }
}

#[cfg(not(target_arch = "wasm32"))]
struct FinishInFlight<'a> {
    pool: &'a Pool,
}

#[cfg(not(target_arch = "wasm32"))]
impl Drop for FinishInFlight<'_> {
    fn drop(&mut self) {
        self.pool.finish_job();
        note_jobs_skipped(1);
    }
}

#[cfg(not(target_arch = "wasm32"))]
const LANDING_IDLE: u8 = 0;
#[cfg(not(target_arch = "wasm32"))]
const LANDING_AWAITING: u8 = 1;
#[cfg(not(target_arch = "wasm32"))]
const LANDING_LANDED: u8 = 2;

// Tells a renderer that drew a placeholder when a pipeline lands, so it
// draws again with the pipeline instead of the placeholder.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Default)]
pub(crate) struct Landing {
    queued: AtomicU64,
    built: AtomicU64,
    // Single-atomic state machine (IDLE -> AWAITING -> LANDED -> IDLE) so
    // clearing an await cannot race with a concurrent completion setting landed.
    state: AtomicU8,
    wake: OnceLock<Box<dyn Fn() + Send + Sync>>,
}

#[cfg(not(target_arch = "wasm32"))]
impl Landing {
    // The pipelines the background threads have built.
    pub(crate) fn built(&self) -> u64 {
        self.built.load(Ordering::Acquire)
    }

    // Whether a queued pipeline has not been built yet.
    pub(crate) fn in_flight(&self) -> bool {
        self.queued.load(Ordering::Acquire) != self.built()
    }

    // Waits for the next pipeline to land: a frame drew a placeholder.
    // One built since `since`, a count of `Self::built` the frame read
    // when it started, has landed already.
    pub(crate) fn await_since(&self, since: u64) {
        // SeqCst pairs with `complete_without_wake` across `built` and `state`.
        let _armed = self.state.compare_exchange(
            LANDING_IDLE,
            LANDING_AWAITING,
            Ordering::SeqCst,
            Ordering::Acquire,
        );
        if self.built.load(Ordering::SeqCst) != since {
            let _landed = self.state.compare_exchange(
                LANDING_AWAITING,
                LANDING_LANDED,
                Ordering::AcqRel,
                Ordering::Acquire,
            );
        }
    }

    // Drops any stale await or landed mark once a drawn frame replaces all
    // stand-ins with final pixels.
    pub(crate) fn clear_await(&self) {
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

    fn after_build(&self) {
        self.complete(1);
    }

    pub(super) fn abandon_without_wake(&self, count: usize) -> bool {
        count > 0 && self.complete_without_wake(count as u64)
    }

    pub(super) fn notify_wake(&self) {
        if let Some(wake) = self.wake.get() {
            wake();
        }
    }

    fn complete_without_wake(&self, count: u64) -> bool {
        self.built.fetch_add(count, Ordering::SeqCst);
        self.state
            .compare_exchange(
                LANDING_AWAITING,
                LANDING_LANDED,
                Ordering::SeqCst,
                Ordering::Acquire,
            )
            .is_ok()
    }

    fn complete(&self, count: u64) {
        if self.complete_without_wake(count) {
            self.notify_wake();
        }
    }
}

// Warm-up workers compile recorded and demanded shaders off-frame so the first
// frame avoids serial waits. Desktop Metal starts at `INITIAL_WARM_UPS` (4) to
// limit overlapping driver buffers on warm binary-archive loads, then expands
// to this ceiling once a compile job reaches `SLOW_COMPILE_EXPAND` (75 ms).
#[cfg(not(target_arch = "wasm32"))]
fn warm_up_threads(backend: wgpu::Backend) -> usize {
    let cores = std::thread::available_parallelism().map_or(1, std::num::NonZero::get);
    match backend {
        // A keyboard extension runs in about 177 MB on iOS. Each concurrent
        // Metal pipeline compile holds its Naga IR, MSL, and compiler-service
        // output in the process until it lands; running one compiler thread
        // total prevents two large shaders from overlapping in memory during
        // cold starts after an update (iPhone 17 Pro Max).
        wgpu::Backend::Metal
            if cfg!(any(
                target_os = "ios",
                target_os = "visionos",
                target_os = "watchos"
            )) =>
        {
            0
        }
        wgpu::Backend::Metal => cores.saturating_sub(2).clamp(3, 10),
        _ => (cores / 2).clamp(1, 3),
    }
}

#[cfg(not(target_arch = "wasm32"))]
type Job = Box<dyn FnOnce() + Send + 'static>;
#[cfg(target_arch = "wasm32")]
type Job = Box<dyn FnOnce()>;

/// What a value crossing to the compiler threads must be: `Send` where
/// those threads exist, nothing on the web, where wgpu handles are single-threaded
/// and the compiler runs nothing.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) trait CompilerSend: Send {}
#[cfg(not(target_arch = "wasm32"))]
impl<T: Send + ?Sized> CompilerSend for T {}
#[cfg(target_arch = "wasm32")]
pub(crate) trait CompilerSend {}
#[cfg(target_arch = "wasm32")]
impl<T: ?Sized> CompilerSend for T {}

/// What a value shared with the compiler threads must be: `Sync` where
/// those threads exist, nothing on the web.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) trait CompilerSync: Sync {}
#[cfg(not(target_arch = "wasm32"))]
impl<T: Sync + ?Sized> CompilerSync for T {}
#[cfg(target_arch = "wasm32")]
pub(crate) trait CompilerSync {}
#[cfg(target_arch = "wasm32")]
impl<T: ?Sized> CompilerSync for T {}

/// Why a pipeline is queued, which decides the thread that builds it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CompileLane {
    // A stand-in drawn while a draw's own pipeline compiles so frames keep
    // showing content instead of leaving draws out.
    StandIn,
    /// A frame drew without this pipeline, with a stand-in, a placeholder or
    /// fallback triangles, or left its draw out, until it is ready.
    Demanded,
    /// No frame has asked for this pipeline yet; it is built ahead of its
    /// first use.
    WarmUp,
    /// Only a later frame may ask for this pipeline: held until the frame
    /// queuing it ends, then queued behind the warm-ups, so it never takes a
    /// thread from a pipeline the frame draws with.
    Later,
}

/// Runs pipeline creation on background threads, so a draw finds its
/// pipeline ready instead of paying the driver's compile inside the frame.
/// Each [`CompileLane`] starts its jobs in the order they were queued. One
/// thread takes only demanded jobs, so a pipeline a frame is waiting for
/// never queues behind warm-ups, which take seconds each on a slow device's
/// driver. While `spread_demand` is on, the warm-up threads take a
/// waiting demanded job before their own, so a screen of new materials
/// compiles on all of them. The threads
/// end with the last handle, which skips the jobs they had not started and
/// waits, up to `LANE_FINISH_WAIT`, for the ones they had.
#[derive(Clone, Default)]
pub(crate) struct PipelineCompiler {
    #[cfg(not(target_arch = "wasm32"))]
    workers: Option<Arc<Workers>>,
    #[cfg(target_arch = "wasm32")]
    first_frame: std::rc::Rc<FirstFrame>,
    // On WebGL, the builds that link one a frame (see `paced`), and on
    // WebGPU the warm-ups built in idle periods, shared by every handle, and
    // how this handle builds.
    #[cfg(target_arch = "wasm32")]
    paced: std::rc::Rc<std::cell::RefCell<Queues>>,
    #[cfg(target_arch = "wasm32")]
    paced_landing: std::rc::Rc<PacedLanding>,
    // Whether a paced WebGPU compile launched by this compiler is in flight.
    #[cfg(target_arch = "wasm32")]
    paced_async_in_flight: std::rc::Rc<std::cell::Cell<bool>>,
    // The landings of the pipelines a draw may stand in for: paced builds
    // and pipelines the browser compiled in the background.
    #[cfg(target_arch = "wasm32")]
    landings: std::rc::Rc<std::cell::Cell<u64>>,
    #[cfg(target_arch = "wasm32")]
    background_warm_ups: std::rc::Rc<BackgroundWarmUps>,
    #[cfg(target_arch = "wasm32")]
    builds: WebBuilds,
}

#[cfg(any(target_arch = "wasm32", test))]
mod web_pacing;
#[cfg(test)]
pub(crate) use web_pacing::MOVING_FRAMES_PER_BUILD;
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) use web_pacing::PacedLanding;
#[cfg(target_arch = "wasm32")]
use web_pacing::{BackgroundWarmUps, FirstFrame, WebBuilds};

/// The jobs waiting for a compiler thread, or on WebGL for a frame's end, per lane.
#[derive(Default)]
struct Queues {
    #[cfg(not(target_arch = "wasm32"))]
    stand_ins: VecDeque<Job>,
    // The stand-ins queued or building.
    #[cfg(not(target_arch = "wasm32"))]
    stand_ins_pending: usize,
    #[cfg(not(target_arch = "wasm32"))]
    active_jobs: usize,
    demanded: VecDeque<Job>,
    warm_up: VecDeque<Job>,
    #[cfg(not(target_arch = "wasm32"))]
    later: Vec<Job>,
    /// Set by the last handle: the threads start nothing more.
    #[cfg(not(target_arch = "wasm32"))]
    closed: bool,
    #[cfg(not(target_arch = "wasm32"))]
    primary_alive: bool,
    #[cfg(not(target_arch = "wasm32"))]
    primary_busy: bool,
    #[cfg(not(target_arch = "wasm32"))]
    ran_demanded: bool,
    #[cfg(not(target_arch = "wasm32"))]
    warm_up_alive: usize,
    #[cfg(not(target_arch = "wasm32"))]
    idle_warm_ups: usize,
    // Set when spawning a role fails while the other role still has a live
    // worker, so that worker drains the orphaned lane off-frame until retry succeeds.
    #[cfg(not(target_arch = "wasm32"))]
    primary_fallback: bool,
    #[cfg(not(target_arch = "wasm32"))]
    warm_up_fallback: bool,
    #[cfg(not(target_arch = "wasm32"))]
    spawn_dirty: bool,
    #[cfg(not(target_arch = "wasm32"))]
    start_pending: bool,
    #[cfg(not(target_arch = "wasm32"))]
    persist_pending: bool,
    // Asked by frames with no compile or by the app's rest: the idle threads
    // let go once no job is left (`worker_pool::RELEASE_AFTER_IDLE_FRAMES`).
    #[cfg(not(target_arch = "wasm32"))]
    release: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum WorkerRole {
    // Only demanded pipelines (never warm-ups).
    DemandedOnly,
    // Warm-ups, plus demanded pipelines when `spread` is enabled.
    #[cfg(not(target_arch = "wasm32"))]
    WarmUp,
    // Sole background compiler thread: demanded first (regardless of `spread`),
    // then warm-ups.
    Single,
}

impl Queues {
    fn push(&mut self, lane: CompileLane, job: Job) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.release = false;
        }
        match lane {
            #[cfg(not(target_arch = "wasm32"))]
            CompileLane::StandIn => self.stand_ins.push_back(job),
            #[cfg(target_arch = "wasm32")]
            CompileLane::StandIn => self.demanded.push_front(job),
            CompileLane::Demanded => self.demanded.push_back(job),
            CompileLane::WarmUp | CompileLane::Later => self.warm_up.push_back(job),
        }
    }

    // The next job a worker with `role` starts; a warm-up thread takes demanded
    // jobs only when `spread`.
    fn next(
        &mut self,
        role: WorkerRole,
        #[cfg_attr(
            target_arch = "wasm32",
            expect(unused_variables, reason = "wasm pacing never splits warm-up workers")
        )]
        spread: bool,
    ) -> Option<Job> {
        match role {
            #[cfg(not(target_arch = "wasm32"))]
            WorkerRole::DemandedOnly => self.demanded.pop_front().or_else(|| {
                self.warm_up_fallback
                    .then(|| self.warm_up.pop_front())
                    .flatten()
            }),
            #[cfg(target_arch = "wasm32")]
            WorkerRole::DemandedOnly => self.demanded.pop_front(),
            #[cfg(not(target_arch = "wasm32"))]
            WorkerRole::WarmUp => {
                let demanded = (spread || self.primary_fallback)
                    .then(|| self.demanded.pop_front())
                    .flatten();
                demanded.or_else(|| self.warm_up.pop_front())
            }
            WorkerRole::Single => self
                .demanded
                .pop_front()
                .or_else(|| self.warm_up.pop_front()),
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn has_any_job(&self) -> bool {
        !self.stand_ins.is_empty() || !self.demanded.is_empty() || !self.warm_up.is_empty()
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn clear_pending(&mut self) -> (usize, [VecDeque<Job>; 3], Vec<Job>) {
        let count = self.stand_ins.len() + self.demanded.len() + self.warm_up.len();
        self.stand_ins_pending = 0;
        self.primary_fallback = false;
        self.warm_up_fallback = false;
        self.spawn_dirty = false;
        self.start_pending = false;
        (
            count,
            [
                std::mem::take(&mut self.stand_ins),
                std::mem::take(&mut self.demanded),
                std::mem::take(&mut self.warm_up),
            ],
            std::mem::take(&mut self.later),
        )
    }

    #[cfg(target_arch = "wasm32")]
    fn is_empty(&self) -> bool {
        self.demanded.is_empty() && self.warm_up.is_empty()
    }
}

/// Where a renderer compiles its pipelines.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PipelineCompilation {
    /// On background threads; until its own pipeline is ready, a draw shows
    /// its placeholder, a first screen's shared stand-in or, for a shape,
    /// fallback triangles, and is left out when it has none of them.
    Background,
    /// Where each is first needed, so no draw uses a stand-in.
    Inline,
}

impl PipelineCompiler {
    pub(crate) fn for_compilation(
        compilation: PipelineCompilation,
        backend: wgpu::Backend,
    ) -> Self {
        match compilation {
            PipelineCompilation::Background => Self::spawn(backend),
            PipelineCompilation::Inline => Self::inactive(),
        }
    }

    /// A compiler that runs nothing: every resource compiles where it is
    /// first needed.
    pub(crate) fn inactive() -> Self {
        Self::default()
    }

    pub(crate) fn spawn(
        #[cfg_attr(
            target_arch = "wasm32",
            expect(unused_variables, reason = "the web build compiles on its one thread")
        )]
        backend: wgpu::Backend,
    ) -> Self {
        #[cfg(not(target_arch = "wasm32"))]
        {
            if cranpose_core::DIAGNOSTICS.background_pipelines.equals("0") {
                return Self::inactive();
            }
            Self {
                workers: Some(Arc::new(Workers {
                    pool: Arc::new(Pool::new(warm_up_threads(backend))),
                })),
            }
        }
        #[cfg(target_arch = "wasm32")]
        {
            Self::inactive()
        }
    }

    // A share of the compiler's workers that can go to another thread: the
    // last share to drop waits there for the builds in flight.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn workers(&self) -> Option<impl Send + 'static> {
        self.workers.clone()
    }

    /// How many threads take warm-ups.
    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(crate) fn warm_up_threads(&self) -> usize {
        self.workers
            .as_ref()
            .map_or(0, |workers| workers.pool.warm_up_limit())
    }

    /// Where the background threads say a pipeline landed; none for an
    /// inactive compiler, whose pipelines build where they are needed.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn landing(&self) -> Option<Arc<Landing>> {
        self.workers
            .as_ref()
            .map(|workers| Arc::clone(&workers.pool.landing))
    }

    // How many of the pipelines this compiler builds landed: its paced
    // builds and those the browser compiled in the background.
    #[cfg(target_arch = "wasm32")]
    pub(crate) fn landings(&self) -> u64 {
        self.landings.get()
    }

    // Counts the landing of pipelines the browser compiled in the
    // background.
    #[cfg(target_arch = "wasm32")]
    pub(crate) fn note_landing(&self) {
        self.landings.set(self.landings.get().wrapping_add(1));
    }

    pub(crate) fn is_active(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.workers.is_some()
        }
        #[cfg(target_arch = "wasm32")]
        {
            self.builds == WebBuilds::Paced
        }
    }

    #[inline]
    pub(crate) fn queue_state(&self, queued_epoch: u64) -> QueueState {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.workers
                .as_ref()
                .map_or(QueueState::BuildInline, |workers| {
                    workers.pool.queue_state(queued_epoch)
                })
        }
        #[cfg(target_arch = "wasm32")]
        {
            if !self.is_active() {
                QueueState::BuildInline
            } else if queued_epoch == 1 {
                QueueState::InFlight
            } else {
                QueueState::Enqueue
            }
        }
    }

    #[inline]
    pub(crate) fn warm_queue_state(&self, queued_epoch: u64) -> QueueState {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.queue_state(queued_epoch)
        }
        #[cfg(target_arch = "wasm32")]
        {
            if self.builds == WebBuilds::AtFirstUse {
                QueueState::BuildInline
            } else if queued_epoch == 1 {
                QueueState::InFlight
            } else {
                QueueState::Enqueue
            }
        }
    }

    #[inline]
    pub(crate) fn is_in_flight(&self, queued_epoch: u64) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.workers
                .as_ref()
                .is_some_and(|workers| workers.pool.is_in_flight(queued_epoch))
        }
        #[cfg(target_arch = "wasm32")]
        {
            self.is_active() && queued_epoch == 1
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[inline]
    pub(crate) fn has_live_worker(&self) -> bool {
        self.workers
            .as_ref()
            .is_some_and(|workers| workers.pool.has_live_worker())
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[inline]
    pub(crate) fn has_start_pending(&self) -> bool {
        self.workers
            .as_ref()
            .is_some_and(|workers| workers.pool.has_start_pending())
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[inline]
    pub(crate) fn live_epoch(&self) -> u64 {
        self.workers
            .as_ref()
            .map_or(1, |workers| workers.pool.live_epoch())
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn start_pending_off_frame(&self) -> bool {
        self.workers
            .as_ref()
            .is_some_and(|workers| workers.pool.start_pending_off_frame())
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn wait_until_idle(&self, timeout: std::time::Duration) -> bool {
        self.workers
            .as_ref()
            .is_none_or(|workers| workers.pool.wait_until_idle(timeout))
    }

    // Whether a warm-up queued on this handle is built ahead of its first
    // use: where `is_active`, and on WebGPU in the page's idle periods.
    pub(crate) fn takes_warm_ups(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.is_active()
        }
        #[cfg(target_arch = "wasm32")]
        {
            self.builds != WebBuilds::AtFirstUse
        }
    }

    // A handle whose builds link one a frame, at the frame's end, where a
    // link holds the browser's GPU process and every frame behind it: WebGL
    // without parallel compile, as Chrome on a Huawei Mate 20 X runs it,
    // where the first open of the demo's Liquid UI tab linked 16 glass
    // programs in a row, ~250 ms each, and the page drew nothing for 4.4 s.
    // A link runs only after a frame whose scene stood still, the app
    // changing nothing it shows, so no input or animation waits behind it;
    // a draw asking for a pipeline that is not built draws its placeholder
    // meanwhile. A scene that never stands still still gets its demanded
    // builds, one per `MOVING_FRAMES_PER_BUILD` frames, and a held pointer
    // none. On WebGPU its warm-ups build in the page's idle periods, once
    // the browser compiles in the background: a Galaxy Tab S7+'s first tap
    // on the demo's tab bar created ten glass pipelines, which compiled in
    // 1.9-2.9 s, and the lens flew without its glass meanwhile. Elsewhere it
    // is this compiler.
    #[cfg_attr(
        not(target_arch = "wasm32"),
        expect(unused_variables, reason = "native builds compile on threads")
    )]
    pub(crate) fn paced(&self, backend: wgpu::Backend, device: &wgpu::Device) -> Self {
        #[cfg(target_arch = "wasm32")]
        {
            let builds = match backend {
                wgpu::Backend::Gl => WebBuilds::Paced,
                wgpu::Backend::BrowserWebGpu if device.serializes_background_compiles() => {
                    WebBuilds::Paced
                }
                wgpu::Backend::BrowserWebGpu => WebBuilds::WarmsInBackground,
                _ => WebBuilds::AtFirstUse,
            };
            if builds != WebBuilds::AtFirstUse {
                return Self {
                    builds,
                    ..self.clone()
                };
            }
        }
        self.clone()
    }

    /// Whether a pipeline queued now is built ahead of the draw that needs it: on the
    /// compiler's threads where they run, on WebGL at a frame's end, and elsewhere on the
    /// web at the end of a frame drawn while none has shown whole yet.
    pub(crate) fn builds_ahead(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.is_active()
        }
        #[cfg(target_arch = "wasm32")]
        {
            self.builds == WebBuilds::Paced || self.first_frame.drawing.get()
        }
    }

    // On WebGPU, queues `make`, which makes a warm-up's shader module, to
    // run in the page's idle periods ahead of the warm-ups.
    #[cfg(target_arch = "wasm32")]
    pub(crate) fn make_module_ahead(&self, make: impl FnOnce() + 'static) {
        if self.builds == WebBuilds::WarmsInBackground {
            self.background_warm_ups
                .modules
                .borrow_mut()
                .push_back(Box::new(make));
        }
    }

    // The browser compiles the pipelines created from now on in the
    // background, so the warm-ups that waited for it may build.
    #[cfg(target_arch = "wasm32")]
    pub(crate) fn compile_in_background(&self) {
        self.background_warm_ups.compiling_in_background.set(true);
    }

    #[cfg(target_arch = "wasm32")]
    pub(crate) fn is_compiling_in_background(&self) -> bool {
        self.background_warm_ups.compiling_in_background.get()
    }

    /// Starts a frame drawn while none has shown whole yet: the jobs queued
    /// until [`Self::end_frame`] run there, after the frame's own builds, so
    /// the browser compiles those first.
    #[cfg(target_arch = "wasm32")]
    pub(crate) fn begin_first_frame(&self) {
        self.first_frame.drawing.set(true);
    }

    /// Ends the drawing frame: queues the jobs it held on [`CompileLane::Later`] behind the
    /// warm-ups, or on the web runs the jobs a first frame held, and on paced web backends the
    /// next one waiting as the frame's `scene_motion` allows (see [`Self::paced`]).
    #[cfg_attr(
        not(target_arch = "wasm32"),
        expect(unused_variables, reason = "threads build ahead whatever the frame")
    )]
    pub(crate) fn end_frame(&self, scene_motion: SceneMotion, device: &wgpu::Device) {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(workers) = self.workers.as_ref() {
            workers.pool.flush_later(CallContext::current());
        }
        #[cfg(target_arch = "wasm32")]
        self.end_frame_web(scene_motion, device);
    }

    // After a frame's submit: when a frame ran a paced build, the next one
    // waits until the browser's GPU process has done the work submitted so
    // far, the build's link among it (see `end_frame`).
    #[cfg(target_arch = "wasm32")]
    pub(crate) fn watch_paced_landing(&self, queue: &wgpu::Queue) {
        self.paced_landing.watch(queue);
    }

    // After a frame that submitted nothing, as one that keeps the stand-ins
    // of the frame before: see `PacedLanding::watch_unsubmitted`.
    #[cfg(target_arch = "wasm32")]
    pub(crate) fn watch_paced_landing_unsubmitted(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) {
        self.paced_landing.watch_unsubmitted(device, queue);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[inline]
    pub(crate) fn enter_frame(&self) -> FrameGuard {
        if self.workers.is_none() {
            return FrameGuard::INACTIVE;
        }
        let (builds_before, prev) = crate::thread_state::with(|state| {
            let prev = state.background_frame.replace(true);
            (state.thread_builds.get(), prev)
        });
        FrameGuard {
            builds_before,
            prev,
            active: true,
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[inline]
    pub(crate) fn finish_frame(
        &self,
        mut guard: FrameGuard,
        outcome: Option<&crate::render::FrameGraphSubmit>,
    ) {
        if !guard.active {
            return;
        }
        guard.active = false;
        let prev = guard.prev;
        let builds_before = guard.builds_before;
        let check_spread = matches!(
            outcome,
            Some(
                crate::render::FrameGraphSubmit::Submitted | crate::render::FrameGraphSubmit::Empty
            )
        );
        // Evaluate and notify `spread_demand` while `background_frame` is still
        // armed AND under explicit `CallContext::InFrame`, so a busy primary
        // worker never triggers `SpawnPlan` on the render thread.
        crate::thread_state::with(|state| {
            if check_spread {
                let no_builds = state.thread_builds.get() == builds_before;
                self.spread_demand_with_context(no_builds, CallContext::InFrame);
            }
            state.background_frame.set(prev);
        });
        if let Some(workers) = self.workers.as_ref() {
            workers.pool.note_frame();
        }
    }

    // Asks the idle compiler threads to let go once no job is left, as the
    // app rests: warm-up threads exit and parsed shader modules drop.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn release_when_idle(&self) {
        if let Some(workers) = self.workers.as_ref() {
            workers.pool.release_when_idle();
        }
    }

    /// Whether the warm-up threads take demanded jobs before their own. A
    /// frame that built a pipeline itself turns it off: on a driver that
    /// serializes much of each compile, compiles beside the frame's own slow
    /// it several times (a Mali blit: 33 ms alone, 180 ms beside three
    /// glass compiles), and the frame shows nothing until it is done.
    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(crate) fn spread_demand(&self, spread: bool) {
        self.spread_demand_with_context(spread, CallContext::current());
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn spread_demand_with_context(&self, spread: bool, context: CallContext) {
        if let Some(workers) = self.workers.as_ref()
            && workers.pool.spread.swap(spread, Ordering::AcqRel) != spread
            && spread
        {
            // A thread that read the old value under the lock is waiting
            // by the time the lock is free.
            workers.pool.update_and_wake(context, |_| {});
        }
    }

    /// Queues `job` on `lane`'s thread, behind the jobs already waiting there, or holds
    /// it to the frame's end on [`CompileLane::Later`]; on WebGL it waits for its turn at
    /// a frame's end, and elsewhere on the web for the end of a frame drawn while none
    /// has shown whole yet. An inactive compiler drops it, and the
    /// caller compiles at first use as before.
    pub(crate) fn enqueue(
        &self,
        lane: CompileLane,
        job: impl FnOnce() + CompilerSend + 'static,
    ) -> u64 {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let Some(workers) = self.workers.as_ref() else {
                return 0;
            };
            let job: Job = if lane == CompileLane::StandIn {
                let landed = StandInLanded(Arc::clone(&workers.pool));
                Box::new(move || {
                    job();
                    drop(landed);
                })
            } else {
                Box::new(job)
            };
            workers.pool.enqueue_job(CallContext::current(), lane, job)
        }
        #[cfg(target_arch = "wasm32")]
        {
            match self.builds {
                WebBuilds::Paced => self.paced.borrow_mut().push(lane, Box::new(job)),
                _ if self.first_frame.drawing.get() => {
                    self.first_frame.held.borrow_mut().push(Box::new(job));
                }
                WebBuilds::WarmsInBackground if lane == CompileLane::WarmUp => {
                    self.background_warm_ups
                        .jobs
                        .borrow_mut()
                        .push_back(Box::new(job));
                }
                WebBuilds::WarmsInBackground | WebBuilds::AtFirstUse => drop((lane, job)),
            }
            1
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) struct FrameGuard {
    builds_before: u64,
    prev: bool,
    active: bool,
}

#[cfg(not(target_arch = "wasm32"))]
impl FrameGuard {
    const INACTIVE: Self = Self {
        builds_before: 0,
        prev: false,
        active: false,
    };
}

#[cfg(not(target_arch = "wasm32"))]
impl Drop for FrameGuard {
    fn drop(&mut self) {
        if self.active {
            let prev = self.prev;
            let _: Option<()> =
                crate::thread_state::try_with(|state| state.background_frame.set(prev));
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[path = "tests/pipeline_compiler_tests.rs"]
pub(crate) mod tests;
