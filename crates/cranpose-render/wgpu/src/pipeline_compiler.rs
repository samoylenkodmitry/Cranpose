use std::collections::VecDeque;
#[cfg(not(target_arch = "wasm32"))]
use std::sync::{Arc, atomic::Ordering};

#[cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
mod compile_hold;
#[cfg(not(target_arch = "wasm32"))]
mod heap_release;
#[cfg(not(target_arch = "wasm32"))]
mod landing;
#[cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
mod spawn_failure;
#[cfg(not(target_arch = "wasm32"))]
mod worker_pool;

#[cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
pub use compile_hold::{CompileHoldGuard, CompileHoldPoint};
#[cfg(not(target_arch = "wasm32"))]
pub use heap_release::set_heap_release;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use landing::Landing;
#[cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
pub use spawn_failure::WorkerSpawnFailureGuard;
#[cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
pub(crate) use spawn_failure::should_fail_spawn;
#[cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
pub use worker_pool::background_compile_threads;
#[cfg(not(target_arch = "wasm32"))]
use worker_pool::{CallContext, Pool, StandInLanded, Workers};
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use worker_pool::{
    clear_parsed_shaders_if_all_idle, spawn_named_thread_with_stack, wake_worker_for_persist,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum BarrierUpdate {
    Replace,
    Merge,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum QueueState {
    BuildInline,
    InFlight,
    Enqueue,
}

use crate::{frame_packet::SceneMotion, pending_pipelines::PendingPipeline};

#[cfg(not(target_arch = "wasm32"))]
pub(crate) static JOBS_IN_FLIGHT: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

#[cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
#[doc(hidden)]
pub fn background_compiles_in_flight() -> usize {
    JOBS_IN_FLIGHT.load(Ordering::Acquire)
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
    built: bool,
}

#[cfg(not(target_arch = "wasm32"))]
impl Drop for FinishInFlight<'_> {
    fn drop(&mut self) {
        if !self.built {
            self.pool.landing.after_lost_build();
        }
        self.pool.finish_job();
        note_jobs_skipped(1);
    }
}

// Warm-up workers compile recorded and demanded shaders off-frame so the first
// frame avoids serial waits. Desktop Metal starts at `INITIAL_WARM_UPS` (4) to
// limit overlapping driver buffers on warm binary-archive loads, then expands
// to this ceiling once a compile job reaches `SLOW_COMPILE_EXPAND` (75 ms).
#[cfg(not(target_arch = "wasm32"))]
fn warm_up_threads(
    backend: wgpu::Backend,
    first_screen: crate::pipeline_disk_cache::FirstScreenPipelines,
) -> usize {
    let cores = std::thread::available_parallelism().map_or(1, std::num::NonZero::get);
    match backend {
        // A keyboard extension runs in about 177 MB on iOS. Each concurrent
        // Metal pipeline compile holds its Naga IR, MSL, and compiler-service
        // output in the process until it lands; running one compiler thread
        // total prevents two large shaders from overlapping in memory during
        // cold starts after an update (iPhone 17 Pro Max). On a `Compiled`
        // relaunch of the same build, the OS Metal cache already holds compiled
        // binaries, so two warm-up workers load them in parallel without
        // cold-compile memory spikes or SimMetalHost contention.
        wgpu::Backend::Metal
            if cfg!(any(
                target_os = "ios",
                target_os = "visionos",
                target_os = "watchos"
            )) =>
        {
            match first_screen {
                crate::pipeline_disk_cache::FirstScreenPipelines::Cold => 0,
                crate::pipeline_disk_cache::FirstScreenPipelines::Compiled
                | crate::pipeline_disk_cache::FirstScreenPipelines::Cached => 2,
            }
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
    /// The frame drew without this pipeline: a glass its last look, or a
    /// surface with a pipeline that costs more. Built behind the demanded
    /// ones.
    Covered,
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
    // The builds that run at the end of frames and between them (see
    // `paced`), shared by every handle.
    #[cfg(target_arch = "wasm32")]
    paced: std::rc::Rc<std::cell::RefCell<Queues>>,
    #[cfg(target_arch = "wasm32")]
    paced_landing: std::rc::Rc<PacedLanding>,
    // The landings of the pipelines a draw may stand in for: paced builds
    // and pipelines the browser compiled in the background.
    #[cfg(target_arch = "wasm32")]
    landings: std::rc::Rc<std::cell::Cell<u64>>,
    #[cfg(target_arch = "wasm32")]
    is_webgpu: bool,
    // Whether a WebGPU page has shown a whole frame. Until then a draw builds
    // its pipeline at once, because the first frame waits for all of them.
    #[cfg(target_arch = "wasm32")]
    compiling_in_background: std::rc::Rc<std::cell::Cell<bool>>,
    #[cfg(target_arch = "wasm32")]
    builds: WebBuilds,
}

mod demand_queue;
use demand_queue::DemandQueue;
#[cfg(any(target_arch = "wasm32", test))]
mod web_pacing;
#[cfg(test)]
pub(crate) use web_pacing::MOVING_FRAMES_PER_BUILD;
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) use web_pacing::PacedLanding;
#[cfg(target_arch = "wasm32")]
use web_pacing::{FirstFrame, WebBuilds};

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
    demanded: DemandQueue,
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
    release: Release,
}

// How far the idle compiler threads are with letting go.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Release {
    #[default]
    Unasked,
    Asked,
    // No warm-up thread is left and the heap's free pages went back.
    Done,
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
            self.release = Release::Unasked;
        }
        match lane {
            #[cfg(not(target_arch = "wasm32"))]
            CompileLane::StandIn => self.stand_ins.push_back(job),
            #[cfg(target_arch = "wasm32")]
            CompileLane::StandIn => self.demanded.push_stand_in(job),
            CompileLane::Demanded => self.demanded.push_missing(job),
            CompileLane::Covered => self.demanded.push_covered(job),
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

    // Whether the thread that let go under this lock is the one that releases
    // the heap: the free pages of a warm-up thread come with its end.
    #[cfg(not(target_arch = "wasm32"))]
    fn takes_heap_release(&mut self) -> bool {
        let takes = self.release == Release::Asked && self.warm_up_alive == 0;
        if takes {
            self.release = Release::Done;
        }
        takes
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn has_any_job(&self) -> bool {
        !self.stand_ins.is_empty() || !self.demanded.is_empty() || !self.warm_up.is_empty()
    }

    // Whether a thread has something to do: a job or the ask to let go.
    #[cfg(not(target_arch = "wasm32"))]
    fn has_work(&self) -> bool {
        self.has_any_job() || self.release == Release::Asked
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn clear_pending(&mut self) -> (usize, [VecDeque<Job>; 2], (DemandQueue, Vec<Job>)) {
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
                std::mem::take(&mut self.warm_up),
            ],
            (
                std::mem::take(&mut self.demanded),
                std::mem::take(&mut self.later),
            ),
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
        #[cfg(not(target_arch = "wasm32"))]
        first_screen: crate::pipeline_disk_cache::FirstScreenPipelines,
    ) -> Self {
        match compilation {
            #[cfg(not(target_arch = "wasm32"))]
            PipelineCompilation::Background => Self::spawn_for_launch(backend, first_screen),
            #[cfg(target_arch = "wasm32")]
            PipelineCompilation::Background => Self::spawn(backend),
            PipelineCompilation::Inline => Self::inactive(),
        }
    }

    /// A compiler that runs nothing: every resource compiles where it is
    /// first needed.
    pub(crate) fn inactive() -> Self {
        Self::default()
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn spawn_for_launch(
        backend: wgpu::Backend,
        first_screen: crate::pipeline_disk_cache::FirstScreenPipelines,
    ) -> Self {
        if cranpose_core::DIAGNOSTICS.background_pipelines.equals("0") {
            return Self::inactive();
        }
        Self {
            workers: Some(Arc::new(Workers {
                pool: Arc::new(Pool::new(warm_up_threads(backend, first_screen))),
            })),
        }
    }

    #[cfg(any(test, target_arch = "wasm32"))]
    pub(crate) fn spawn(backend: wgpu::Backend) -> Self {
        #[cfg(not(target_arch = "wasm32"))]
        {
            Self::spawn_for_launch(
                backend,
                crate::pipeline_disk_cache::FirstScreenPipelines::Cold,
            )
        }
        #[cfg(target_arch = "wasm32")]
        {
            Self {
                is_webgpu: backend == wgpu::Backend::BrowserWebGpu,
                ..Self::inactive()
            }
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

    // Whether a frame has to leave some built pipeline out. Nearly every frame
    // has none, so a draw asks this before it looks its own pipeline up.
    #[inline]
    pub(crate) fn holds_pipelines(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.workers
                .as_ref()
                .is_some_and(|workers| workers.pool.landing.holds_slots())
        }
        #[cfg(target_arch = "wasm32")]
        {
            false
        }
    }

    pub(crate) fn holds_pipeline(&self, slot_addr: usize) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.workers
                .as_ref()
                .is_some_and(|workers| workers.pool.landing.holds_slot(slot_addr))
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = slot_addr;
            false
        }
    }

    // Notes that the frame being drawn left a draw out for each of `deps`.
    pub(crate) fn note_missed(&self, deps: &[PendingPipeline]) {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(workers) = &self.workers {
            workers.pool.landing.note_missed(deps);
        }
        #[cfg(target_arch = "wasm32")]
        let _ = deps;
    }

    pub(crate) fn holding_effects(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.workers
                .as_ref()
                .is_some_and(|workers| workers.pool.landing.holding_effects())
        }
        #[cfg(target_arch = "wasm32")]
        {
            false
        }
    }

    pub(crate) fn is_active(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.workers.is_some()
        }
        #[cfg(target_arch = "wasm32")]
        {
            match self.builds {
                WebBuilds::AtFirstUse => false,
                WebBuilds::Paced => true,
                WebBuilds::PacedInBackground => self.compiling_in_background.get(),
            }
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
    // use: where `is_active`, and on WebGPU once the browser compiles in the
    // background.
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
    // none until it rests, which AppShell decides. Where the browser
    // compiles in the background, no frame waits for a build: a held pointer
    // then counts as a moving scene. A few build at once there at most: the
    // demo's Liquid UI tab asks for 36 pipelines in its first seconds, and
    // their compiles took the threads that its scroll needs. Its warm-ups
    // build while the page rests: a Galaxy Tab S7+'s first tap on the demo's
    // tab bar created ten glass pipelines, which compiled in 1.9-2.9 s, and
    // the lens flew without its glass meanwhile. Elsewhere it is this
    // compiler.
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
                wgpu::Backend::BrowserWebGpu => WebBuilds::PacedInBackground,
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
            self.is_active() || self.first_frame.drawing.get()
        }
    }

    // The lane of a pipeline whose draw looks the same without it, or `None`
    // while its build would hold up the first picture or the frames after it.
    // A page on the web that always moves runs no warm-ups.
    #[cfg_attr(
        not(target_arch = "wasm32"),
        expect(unused_variables, reason = "native builds compile on threads")
    )]
    pub(crate) fn spare_lane(&self, device: &wgpu::Device) -> Option<CompileLane> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            Some(CompileLane::WarmUp)
        }
        #[cfg(target_arch = "wasm32")]
        {
            (!self.first_frame.awaits_picture.get()
                && !self.first_frame.drawing.get()
                && !self.frames_wait_for_builds(device))
            .then_some(CompileLane::Covered)
        }
    }

    // The builds of `spare_lane` wait until a frame that left out no draw shows.
    #[cfg(target_arch = "wasm32")]
    pub(crate) fn begin_first_picture(&self) {
        self.first_frame.awaits_picture.set(true);
    }

    // A frame that left out no draw showed, so the builds of `spare_lane` hold
    // up no first picture.
    #[cfg(target_arch = "wasm32")]
    pub(crate) fn showed_first_picture(&self) {
        self.first_frame.awaits_picture.set(false);
    }

    // The browser compiles the pipelines created from now on in the
    // background, so the warm-ups that waited for it may build.
    #[cfg(target_arch = "wasm32")]
    pub(crate) fn compile_in_background(&self) {
        self.compiling_in_background.set(true);
    }

    #[cfg(target_arch = "wasm32")]
    pub(crate) fn is_compiling_in_background(&self) -> bool {
        self.compiling_in_background.get()
    }

    // Builds the pipelines of a page that records its first screen for later
    // launches: a scene in motion does not hold them back.
    #[cfg(target_arch = "wasm32")]
    pub(crate) fn begin_recording(&self) {
        self.paced_landing.begin_recording();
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
        self.end_drawn_frame(scene_motion, device);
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
        if let Some(workers) = self.workers.as_ref()
            && workers.pool.release_when_idle()
        {
            workers.pool.start_pending_off_frame();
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
            let warms = lane == CompileLane::WarmUp && self.builds != WebBuilds::AtFirstUse;
            if !self.is_active() && self.first_frame.drawing.get() {
                self.first_frame.held.borrow_mut().push(Box::new(job));
            } else if self.is_active() || warms {
                self.paced.borrow_mut().push(lane, Box::new(job));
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
