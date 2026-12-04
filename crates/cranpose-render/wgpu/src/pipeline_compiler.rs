#[cfg(not(target_arch = "wasm32"))]
use std::sync::{
    Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError,
    atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    mpsc::{self, Receiver, Sender},
};

mod queues;
#[cfg(target_arch = "wasm32")]
use queues::MAX_QUEUED_WARM_UPS;
pub(crate) use queues::{DemandSlot, QueuedDemand, QueuedWarmUp};
use queues::{Job, Queues, WorkerRole};

use crate::frame_packet::SceneMotion;

#[cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
static JOBS_IN_FLIGHT: AtomicUsize = AtomicUsize::new(0);

#[cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
#[doc(hidden)]
pub fn background_compiles_in_flight() -> usize {
    JOBS_IN_FLIGHT.load(Ordering::Acquire)
}

#[cfg(not(target_arch = "wasm32"))]
fn note_jobs_queued(
    #[cfg_attr(
        not(feature = "test-support"),
        expect(unused_variables, reason = "only test-support tracks queued job count")
    )]
    count: usize,
) {
    #[cfg(feature = "test-support")]
    JOBS_IN_FLIGHT.fetch_add(count, Ordering::AcqRel);
}

#[cfg(not(target_arch = "wasm32"))]
fn note_jobs_skipped(
    #[cfg_attr(
        not(feature = "test-support"),
        expect(unused_variables, reason = "only test-support tracks queued job count")
    )]
    count: usize,
) {
    #[cfg(feature = "test-support")]
    if count > 0 {
        JOBS_IN_FLIGHT.fetch_sub(count, Ordering::AcqRel);
    }
}

#[cfg(not(target_arch = "wasm32"))]
struct FinishInFlight;

#[cfg(not(target_arch = "wasm32"))]
impl Drop for FinishInFlight {
    fn drop(&mut self) {
        #[cfg(feature = "test-support")]
        JOBS_IN_FLIGHT.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Tells a renderer that drew a placeholder when a pipeline lands, so it
/// draws again with the pipeline instead of the placeholder.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Default)]
pub(crate) struct Landing {
    queued: AtomicU64,
    built: AtomicU64,
    awaited: AtomicBool,
    landed: AtomicBool,
    wake: OnceLock<Box<dyn Fn() + Send + Sync>>,
}

#[cfg(not(target_arch = "wasm32"))]
impl Landing {
    /// The pipelines the background threads have built.
    pub(crate) fn built(&self) -> u64 {
        self.built.load(Ordering::Acquire)
    }

    /// Whether a queued pipeline has not been built yet.
    pub(crate) fn in_flight(&self) -> bool {
        self.queued.load(Ordering::Acquire) != self.built()
    }

    /// Waits for the next pipeline to land: a frame drew a placeholder.
    /// One built since `since`, a count of [`Self::built`] the frame read
    /// when it started, has landed already.
    pub(crate) fn await_since(&self, since: u64) {
        self.awaited.store(true, Ordering::Release);
        if self.built() != since && self.awaited.swap(false, Ordering::AcqRel) {
            self.landed.store(true, Ordering::Release);
        }
    }

    /// Whether a pipeline landed since a frame drew a placeholder; reading
    /// it clears it.
    pub(crate) fn take_landed(&self) -> bool {
        self.landed.swap(false, Ordering::AcqRel)
    }

    /// Calls `wake` when an awaited pipeline lands, from the thread that
    /// built it. Only the first call installs.
    pub(crate) fn wake_with(&self, wake: Box<dyn Fn() + Send + Sync>) {
        let _ = self.wake.set(wake);
    }

    /// Whether a pipeline landed since a frame drew a placeholder.
    pub(crate) fn landed(&self) -> bool {
        self.landed.load(Ordering::Acquire)
    }

    pub(crate) fn has_wake(&self) -> bool {
        self.wake.get().is_some()
    }

    fn after_build(&self) {
        self.built.fetch_add(1, Ordering::AcqRel);
        if self.awaited.swap(false, Ordering::AcqRel) {
            self.landed.store(true, Ordering::Release);
            if let Some(wake) = self.wake.get() {
                wake();
            }
        }
    }
}

/// How long the last handle waits for a lane to finish the pipeline it is
/// building. A process that exits while a thread is inside the driver's
/// pipeline compile can crash in the driver's own teardown (NVIDIA's does,
/// #859), so a dropped compiler lets that compile end; a driver slower than
/// this is left to it rather than holding the dropping thread.
#[cfg(not(target_arch = "wasm32"))]
const LANE_FINISH_WAIT: web_time::Duration = web_time::Duration::from_secs(5);

/// The warm-up lane's threads: a launch after an update compiles the last
/// launch's first screen there, dozens of pipelines of a few hundred
/// milliseconds each on a slow device's driver, and one thread left its
/// first frame waiting for them one at a time. Metal compiles in the
/// system's compiler service, side by side, while the thread that asked
/// waits: with no Metal shader cached, the gauntlet's first frame on an
/// Apple M3 Pro (12 cores) waits for 14 pipelines of 40 to 140 ms each, up
/// to five of them for one pass, and on 10 threads each pass starts all of
/// its own at once.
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
    // A stand-in a first screen draws while its own pipeline compiles:
    // every thread takes these first, and starts nothing else until all of
    // them have landed, so the compiles a driver runs side by side do not
    // hold the first frame.
    #[cfg(not(target_arch = "wasm32"))]
    StandIn,
    /// A pipeline required before the visible frame can present (3D scene
    /// pipelines on all platforms, and base 2D/composite pipelines on WebGL2).
    Required,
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
/// driver. While [`Self::spread_demand`] is on, the warm-up threads take a
/// waiting demanded job before their own, so a screen of new materials
/// compiles on all of them. The threads
/// end with the last handle, which skips the jobs they had not started and
/// waits, up to [`LANE_FINISH_WAIT`], for the ones they had.
#[derive(Clone, Default)]
pub(crate) struct PipelineCompiler {
    #[cfg(not(target_arch = "wasm32"))]
    workers: Option<Arc<Workers>>,
    #[cfg(target_arch = "wasm32")]
    frame: std::rc::Rc<std::cell::Cell<u64>>,
    #[cfg(target_arch = "wasm32")]
    required_jobs: std::rc::Rc<std::cell::Cell<usize>>,
    #[cfg(target_arch = "wasm32")]
    demanded_jobs: std::rc::Rc<std::cell::Cell<usize>>,
    #[cfg(target_arch = "wasm32")]
    warm_up_jobs: std::rc::Rc<std::cell::Cell<usize>>,
    #[cfg(target_arch = "wasm32")]
    last_motion: std::rc::Rc<std::cell::Cell<SceneMotion>>,
    #[cfg(target_arch = "wasm32")]
    unread_link: std::rc::Rc<std::cell::Cell<bool>>,
    #[cfg(target_arch = "wasm32")]
    unread_link_was_demanded: std::rc::Rc<std::cell::Cell<bool>>,
    #[cfg(target_arch = "wasm32")]
    holding_frame: std::rc::Rc<std::cell::Cell<bool>>,
    #[cfg(target_arch = "wasm32")]
    has_wanted_shapes: std::rc::Rc<std::cell::Cell<bool>>,
    #[cfg(target_arch = "wasm32")]
    pending_work: PendingBuildWork,
    #[cfg(target_arch = "wasm32")]
    first_frame: std::rc::Rc<FirstFrame>,
    // On WebGL, the builds paced outside frames (see `paced`), and on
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
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) use web_pacing::PacedLanding;
#[cfg(target_arch = "wasm32")]
pub use web_pacing::PendingBuildWork;
#[cfg(target_arch = "wasm32")]
use web_pacing::{BackgroundWarmUps, FirstFrame, WebBuilds};
#[cfg(target_arch = "wasm32")]
pub(crate) use web_pacing::{FrameHold, ShapeWant, has_build_budget};
#[cfg(test)]
pub(crate) use web_pacing::{
    MOVING_FOLLOWUP_FRAMES, MOVING_FRAMES_PER_ASYNC_BUILD, MOVING_FRAMES_PER_BUILD,
};

#[cfg(not(target_arch = "wasm32"))]
#[derive(Default)]
struct Pool {
    queues: Mutex<Queues>,
    queued: Condvar,
    /// Whether the warm-up threads take demanded jobs; set outside the
    /// lock, read under it.
    spread: AtomicBool,
    // Monotonic frame counter advanced only when demanded jobs are pending.
    active_frame: AtomicU64,
    // Mirror of `queues.demanded.len()` so `end_frame` skips atomic increments
    // and locks when nothing is pending.
    demanded_pending: AtomicUsize,
}

#[cfg(not(target_arch = "wasm32"))]
impl Pool {
    fn queues(&self) -> MutexGuard<'_, Queues> {
        self.queues.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn stand_in_landed(&self) {
        let mut queues = self.queues();
        queues.stand_ins_pending -= 1;
        if queues.stand_ins_pending == 0 {
            drop(queues);
            self.queued.notify_all();
        }
    }

    // Waits for the next job a worker with `role` starts; `None` once the pool
    // is closed.
    fn take(&self, role: WorkerRole, landing: &Landing) -> Option<Job> {
        let mut queues = self.queues();
        loop {
            if queues.closed {
                return None;
            }
            if let Some(job) = queues.stand_ins.pop_front() {
                return Some(job);
            }
            if queues.stand_ins_pending == 0 {
                let active_frame = self.active_frame.load(Ordering::Relaxed);
                let effective = match role {
                    WorkerRole::WarmUp if self.spread.load(Ordering::Acquire) => WorkerRole::Single,
                    role => role,
                };
                let (next, dropped) = queues.next(effective, active_frame);
                self.demanded_pending.store(
                    queues.required.len() + queues.demanded.len(),
                    Ordering::Relaxed,
                );
                if dropped > 0 {
                    landing.queued.fetch_sub(dropped as u64, Ordering::AcqRel);
                    note_jobs_skipped(dropped);
                }
                if let Some((job, _)) = next {
                    return Some(job);
                }
            }
            queues = self
                .queued
                .wait(queues)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }
}

// Counts a stand-in landed when its job ends or is dropped unstarted, so a
// compile that panics does not hold the other threads.
#[cfg(not(target_arch = "wasm32"))]
struct StandInLanded(Arc<Pool>);

#[cfg(not(target_arch = "wasm32"))]
impl Drop for StandInLanded {
    fn drop(&mut self) {
        self.0.stand_in_landed();
    }
}

#[cfg(not(target_arch = "wasm32"))]
struct Workers {
    pool: Arc<Pool>,
    /// The jobs on [`CompileLane::Later`] the drawing frame holds. Behind a
    /// mutex only so the handle is `Sync`; only the drawing thread takes it.
    later: Mutex<Vec<Job>>,
    later_pending: AtomicBool,
    /// Each thread says here that it has ended. Behind a mutex only so the
    /// handle is `Sync`; the last handle reads it without locking.
    finished: Mutex<Receiver<()>>,
    threads: usize,
    landing: Arc<Landing>,
}

#[cfg(not(target_arch = "wasm32"))]
impl Drop for Workers {
    fn drop(&mut self) {
        let (skipped_queued, skipped) = {
            let mut queues = self.pool.queues();
            queues.closed = true;
            let skipped_queued = queues.stand_ins.len()
                + queues.required.len()
                + queues.demanded.len()
                + queues.warm_up.len();
            (
                skipped_queued,
                (
                    std::mem::take(&mut queues.stand_ins),
                    std::mem::take(&mut queues.required),
                    std::mem::take(&mut queues.demanded),
                    std::mem::take(&mut queues.warm_up),
                    std::mem::take(self.later.get_mut().unwrap_or_else(PoisonError::into_inner)),
                ),
            )
        };
        drop(skipped);
        note_jobs_skipped(skipped_queued);
        self.pool.queued.notify_all();
        let finished = self
            .finished
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner);
        let deadline = web_time::Instant::now() + LANE_FINISH_WAIT;
        for _ in 0..self.threads {
            let left = deadline.saturating_duration_since(web_time::Instant::now());
            if finished.recv_timeout(left).is_err() {
                log::warn!(
                    "[gpu-pipeline] a compile outlived its renderer by {LANE_FINISH_WAIT:?}"
                );
                break;
            }
        }
    }
}

// A compiler thread named `name` taking jobs from `pool` according to `role`.
#[cfg(not(target_arch = "wasm32"))]
fn spawn_thread(
    name: &str,
    role: WorkerRole,
    pool: &Arc<Pool>,
    finished: &Sender<()>,
    landing: &Arc<Landing>,
) -> std::io::Result<()> {
    let pool = Arc::clone(pool);
    let finished = finished.clone();
    let landing = Arc::clone(landing);
    std::thread::Builder::new()
        .name(name.into())
        .spawn(move || {
            crate::render::mark_thread_off_frame();
            while let Some(job) = pool.take(role, &landing) {
                let _in_flight = FinishInFlight;
                crate::apple_pool::drain_after(job);
                landing.after_build();
            }
            let _ = finished.send(());
        })
        .map(drop)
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

    pub(crate) fn for_renderer(
        compilation: PipelineCompilation,
        backend: wgpu::Backend,
        #[cfg_attr(
            not(target_arch = "wasm32"),
            expect(unused_variables, reason = "only web paces against device capability")
        )]
        device: &wgpu::Device,
        #[cfg(target_arch = "wasm32")] pending_work: PendingBuildWork,
    ) -> Self {
        let compiler = Self::for_compilation(compilation, backend);
        #[cfg(target_arch = "wasm32")]
        let compiler = {
            let compiler = compiler.with_pending_work(pending_work);
            if backend == wgpu::Backend::Gl {
                compiler.paced(backend, device)
            } else {
                compiler
            }
        };
        compiler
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
            let (finished_tx, finished) = mpsc::channel();
            let mut workers = Workers {
                pool: Arc::default(),
                later: Mutex::default(),
                later_pending: AtomicBool::new(false),
                finished: Mutex::new(finished),
                threads: 0,
                landing: Arc::default(),
            };
            let warm_ups = warm_up_threads(backend);
            let primary_role = if warm_ups == 0 {
                WorkerRole::Single
            } else {
                WorkerRole::DemandedOnly
            };
            let spawned = std::iter::once(("cranpose-pipelines", primary_role))
                .chain(std::iter::repeat_n(
                    ("cranpose-warm-up", WorkerRole::WarmUp),
                    warm_ups,
                ))
                .try_for_each(|(name, role)| -> std::io::Result<()> {
                    spawn_thread(name, role, &workers.pool, &finished_tx, &workers.landing)?;
                    workers.threads += 1;
                    Ok(())
                });
            match spawned {
                Ok(()) => Self {
                    workers: Some(Arc::new(workers)),
                },
                Err(error) => {
                    log::error!("[gpu-pipeline] background compiler failed to spawn: {error}");
                    Self::inactive()
                }
            }
        }
        #[cfg(target_arch = "wasm32")]
        {
            Self::inactive()
        }
    }

    /// How many threads take warm-ups.
    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(crate) fn warm_up_threads(&self) -> usize {
        self.workers
            .as_ref()
            .map_or(0, |workers| workers.threads.saturating_sub(1))
    }

    /// Where the background threads say a pipeline landed; none for an
    /// inactive compiler, whose pipelines build where they are needed.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn landing(&self) -> Option<Arc<Landing>> {
        self.workers
            .as_ref()
            .map(|workers| Arc::clone(&workers.landing))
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
    #[cfg(target_arch = "wasm32")]
    fn paced_web_builds(backend: wgpu::Backend, device: &wgpu::Device) -> WebBuilds {
        match backend {
            wgpu::Backend::Gl => WebBuilds::Paced,
            wgpu::Backend::BrowserWebGpu if device.serializes_background_compiles() => {
                WebBuilds::Paced
            }
            wgpu::Backend::BrowserWebGpu => WebBuilds::WarmsInBackground,
            _ => WebBuilds::AtFirstUse,
        }
    }

    #[cfg_attr(
        not(target_arch = "wasm32"),
        expect(unused_variables, reason = "native builds compile on threads")
    )]
    pub(crate) fn paced(&self, backend: wgpu::Backend, device: &wgpu::Device) -> Self {
        #[cfg(target_arch = "wasm32")]
        {
            let builds = Self::paced_web_builds(backend, device);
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

    #[cfg(target_arch = "wasm32")]
    pub(crate) fn with_pending_work(self, pending_work: PendingBuildWork) -> Self {
        Self {
            pending_work,
            ..self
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
            self.refresh_pending_work(None);
        }
    }

    // The browser compiles the pipelines created from now on in the
    // background, so the warm-ups that waited for it may build.
    #[cfg(target_arch = "wasm32")]
    pub(crate) fn compile_in_background(&self) {
        self.background_warm_ups.compiling_in_background.set(true);
    }

    /// Starts a frame drawn while none has shown whole yet: the jobs queued
    /// until [`Self::end_frame`] run there, after the frame's own builds, so
    /// the browser compiles those first.
    #[cfg(target_arch = "wasm32")]
    pub(crate) fn begin_first_frame(&self) {
        self.first_frame.drawing.set(true);
    }

    pub(crate) fn current_frame(&self) -> u64 {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.workers
                .as_ref()
                .map_or(1, |w| w.pool.active_frame.load(Ordering::Relaxed) + 1)
        }
        #[cfg(target_arch = "wasm32")]
        {
            self.frame.get().wrapping_add(1)
        }
    }

    // Ends the drawing frame: on native threads flushes `CompileLane::Later`
    // behind warm-ups; on the web records `scene_motion` without running any
    // compiles or link reads inside frame execution. Does zero atomic writes or
    // queue scans when nothing is pending.
    #[cfg_attr(
        not(target_arch = "wasm32"),
        expect(unused_variables, reason = "threads build ahead whatever the frame")
    )]
    pub(crate) fn end_frame(&self, scene_motion: SceneMotion, device: &wgpu::Device) {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(workers) = self.workers.as_ref() {
            if workers.pool.demanded_pending.load(Ordering::Relaxed) > 0 {
                workers.pool.active_frame.fetch_add(1, Ordering::Relaxed);
            }
            if !workers.later_pending.load(Ordering::Acquire)
                || !workers.later_pending.swap(false, Ordering::AcqRel)
            {
                return;
            }
            let mut later = workers.later.lock().unwrap_or_else(PoisonError::into_inner);
            if later.is_empty() {
                return;
            }
            let active_frame = workers.pool.active_frame.load(Ordering::Relaxed);
            let mut queues = workers.pool.queues();
            let mut queued = 0_usize;
            let mut dropped = 0_usize;
            for job in later.drain(..) {
                dropped += queues.push_with_demand(CompileLane::WarmUp, job, None, active_frame);
                queued += 1;
            }
            drop(queues);
            drop(later);
            let net = queued.saturating_sub(dropped);
            if net > 0 {
                workers
                    .landing
                    .queued
                    .fetch_add(net as u64, Ordering::AcqRel);
                note_jobs_queued(net);
            }
            workers.pool.queued.notify_all();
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

    /// Whether the warm-up threads take demanded jobs before their own. A
    /// frame that built a pipeline itself turns it off: on a driver that
    /// serializes much of each compile, compiles beside the frame's own slow
    /// it several times (a Mali blit: 33 ms alone, 180 ms beside three
    /// glass compiles), and the frame shows nothing until it is done.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn spread_demand(&self, spread: bool) {
        if let Some(workers) = self.workers.as_ref()
            && workers.pool.spread.swap(spread, Ordering::AcqRel) != spread
            && spread
        {
            // A thread that read the old value under the lock is waiting
            // by the time the lock is free.
            drop(workers.pool.queues());
            workers.pool.queued.notify_all();
        }
    }

    /// Queues `job` on `lane`'s thread, behind the jobs already waiting there, or holds
    /// it to the frame's end on [`CompileLane::Later`]; on WebGL it waits for its turn at
    /// a frame's end, and elsewhere on the web for the end of a frame drawn while none
    /// has shown whole yet. An inactive compiler drops it, and the
    /// caller compiles at first use as before.
    pub(crate) fn enqueue(&self, lane: CompileLane, job: impl FnOnce() + CompilerSend + 'static) {
        self.enqueue_with_demand(lane, None, job);
    }

    pub(crate) fn promote_required(&self, slot: &DemandSlot) {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(workers) = self.workers.as_ref() {
            let active_frame = workers.pool.active_frame.load(Ordering::Relaxed);
            let mut queues = workers.pool.queues();
            if queues.promote_to_required(slot, active_frame) {
                workers.pool.demanded_pending.store(
                    queues.required.len() + queues.demanded.len(),
                    Ordering::Relaxed,
                );
                drop(queues);
                workers.pool.queued.notify_all();
            }
        }
        #[cfg(target_arch = "wasm32")]
        if self.builds == WebBuilds::Paced {
            let active_frame = self.frame.get();
            let mut queues = self.paced.borrow_mut();
            if queues.promote_to_required(slot, active_frame) {
                self.required_jobs.set(queues.required.len());
                self.demanded_jobs.set(queues.demanded.len());
                drop(queues);
                self.refresh_pending_work(None);
            }
        }
    }

    pub(crate) fn enqueue_required(
        &self,
        demand: QueuedDemand,
        job: impl FnOnce() + CompilerSend + 'static,
    ) {
        self.enqueue_with_demand(CompileLane::Required, Some(demand), job);
    }

    pub(crate) fn enqueue_demanded(
        &self,
        demand: QueuedDemand,
        job: impl FnOnce() + CompilerSend + 'static,
    ) {
        self.enqueue_with_demand(CompileLane::Demanded, Some(demand), job);
    }

    fn enqueue_with_demand(
        &self,
        lane: CompileLane,
        demand: Option<QueuedDemand>,
        job: impl FnOnce() + CompilerSend + 'static,
    ) {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(workers) = self.workers.as_ref() {
            if lane == CompileLane::Later {
                workers
                    .later
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push(Box::new(job));
                workers.later_pending.store(true, Ordering::Release);
                return;
            }
            let job: Job = if lane == CompileLane::StandIn {
                let landed = StandInLanded(Arc::clone(&workers.pool));
                Box::new(move || {
                    job();
                    drop(landed);
                })
            } else {
                Box::new(job)
            };
            let active_frame = workers.pool.active_frame.load(Ordering::Relaxed);
            let mut queues = workers.pool.queues();
            if lane == CompileLane::StandIn {
                queues.stand_ins_pending += 1;
            }
            let dropped = queues.push_with_demand(lane, job, demand, active_frame);
            workers.pool.demanded_pending.store(
                queues.required.len() + queues.demanded.len(),
                Ordering::Relaxed,
            );
            drop(queues);
            if dropped == 0 {
                workers.landing.queued.fetch_add(1, Ordering::AcqRel);
                note_jobs_queued(1);
            } else if dropped > 1 {
                let excess = dropped - 1;
                workers
                    .landing
                    .queued
                    .fetch_sub(excess as u64, Ordering::AcqRel);
                note_jobs_skipped(excess);
            }
            // A warm-up wakes every thread: the one taking only demanded
            // jobs may be the one woken, and it would leave the job queued.
            workers.pool.queued.notify_all();
        }
        #[cfg(target_arch = "wasm32")]
        match self.builds {
            WebBuilds::Paced => {
                let active_frame = self.frame.get();
                let mut queues = self.paced.borrow_mut();
                queues.push_with_demand(lane, Box::new(job), demand, active_frame);
                self.required_jobs.set(queues.required.len());
                self.demanded_jobs.set(queues.demanded.len());
                self.warm_up_jobs.set(queues.warm_up.len());
                drop(queues);
                self.refresh_pending_work(None);
            }
            _ if self.first_frame.drawing.get() => {
                self.first_frame.held.borrow_mut().push(Box::new(job));
                self.refresh_pending_work(None);
            }
            WebBuilds::WarmsInBackground if lane == CompileLane::WarmUp => {
                let mut jobs = self.background_warm_ups.jobs.borrow_mut();
                if jobs.len() >= MAX_QUEUED_WARM_UPS {
                    drop(jobs.pop_front());
                }
                jobs.push_back(Box::new(job));
                drop(jobs);
                self.refresh_pending_work(None);
            }
            WebBuilds::WarmsInBackground | WebBuilds::AtFirstUse => drop((lane, demand, job)),
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[path = "tests/pipeline_compiler_tests.rs"]
pub(crate) mod tests;
