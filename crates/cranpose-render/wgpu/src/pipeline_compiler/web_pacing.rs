// Web pacing for pipeline builds: WebGL program links (both non-parallel and
// `KHR_parallel_shader_compile`), serialized WebGPU builds (WebKit / Safari),
// and idle warm-ups on parallel WebGPU. Every paced compile and link check
// runs outside frame execution (`build_while_idle` / `step_moving_builds`).

#[cfg(target_arch = "wasm32")]
use std::collections::VecDeque;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

#[cfg(target_arch = "wasm32")]
use super::{Job, MAX_QUEUED_WARM_UPS, PipelineCompiler, WorkerRole};
#[cfg(target_arch = "wasm32")]
use crate::frame_packet::SceneMotion;

// How a web handle builds the pipelines queued on it.
#[cfg(target_arch = "wasm32")]
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum WebBuilds {
    // At their first use, or held until after the first frame.
    #[default]
    AtFirstUse,
    // One at a time outside frames (WebGL and serialized WebGPU).
    Paced,
    // On parallel WebGPU, as at first use, and its warm-ups in the page's idle
    // periods once the browser compiles pipelines in the background.
    WarmsInBackground,
}

// On WebGPU, the warm-ups waiting for the page's idle periods, the shader
// modules made ahead of them, and whether the browser compiles the pipelines
// created from now on in the background: until it does, creating one holds
// the page until it compiled.
#[cfg(target_arch = "wasm32")]
#[derive(Default)]
pub(super) struct BackgroundWarmUps {
    pub(super) compiling_in_background: std::cell::Cell<bool>,
    pub(super) modules: std::cell::RefCell<VecDeque<Job>>,
    pub(super) jobs: std::cell::RefCell<VecDeque<Job>>,
}

// On WebGL without parallel compile, whether the browser's GPU process is
// still on the work that ran the last paced build, whether the next submit
// watches for it, and the moving frames a demanded build has waited since the
// last build.
#[derive(Default)]
pub(crate) struct PacedLanding {
    in_flight: Arc<AtomicBool>,
    watch: std::cell::Cell<bool>,
    moving_frames: std::cell::Cell<u32>,
    steady_moving: std::cell::Cell<bool>,
}

// The moving frames a demanded paced build waits for a still one at most on
// non-parallel WebGL: long enough that brief pauses between touch swipes run no
// link, short enough that an animated scene settles promptly once touch ends.
pub(crate) const MOVING_FRAMES_PER_BUILD: u32 = 20;

// Stride between follow-up demanded builds on an unbroken non-held animated
// scene once the initial wait has elapsed.
const MOVING_FOLLOWUP_FRAMES: u32 = 6;

// Moving-frame stride for backends whose build starts an asynchronous compile
// or background link (serialized WebGPU or parallel-compile WebGL2).
#[cfg(target_arch = "wasm32")]
const MOVING_FRAMES_PER_ASYNC_BUILD: u32 = 2;

// Concurrent background GL program links on contexts supporting
// `KHR_parallel_shader_compile`, keeping each main-thread step to one link.
#[cfg(target_arch = "wasm32")]
const MAX_PARALLEL_GL_LINKS: usize = 4;

impl PacedLanding {
    pub(crate) fn may_build(&self) -> bool {
        !self.in_flight.load(Ordering::Acquire)
    }

    pub(crate) fn built(&self) {
        self.in_flight.store(true, Ordering::Release);
        self.watch.set(true);
        self.moving_frames.set(0);
    }

    pub(crate) fn reset_moving(&self) {
        self.moving_frames.set(0);
        self.steady_moving.set(false);
    }

    #[cfg(target_arch = "wasm32")]
    fn moving_target(&self) -> u32 {
        if self.steady_moving.get() {
            MOVING_FOLLOWUP_FRAMES
        } else {
            MOVING_FRAMES_PER_BUILD
        }
    }

    #[cfg(target_arch = "wasm32")]
    pub(super) fn note_moving_frame(&self) {
        self.moving_frames
            .set(self.moving_frames.get().saturating_add(1));
    }

    #[cfg(target_arch = "wasm32")]
    pub(super) fn is_moving_due(&self) -> bool {
        self.moving_frames.get() >= self.moving_target()
    }

    #[cfg(target_arch = "wasm32")]
    pub(super) fn is_async_moving_due(&self) -> bool {
        self.moving_frames.get() >= MOVING_FRAMES_PER_ASYNC_BUILD
    }

    #[cfg(target_arch = "wasm32")]
    pub(super) fn take_moving_turn(&self) -> bool {
        if !self.is_moving_due() {
            return false;
        }
        self.steady_moving.set(true);
        self.moving_frames.set(0);
        true
    }

    #[cfg(target_arch = "wasm32")]
    pub(super) fn take_async_moving_turn(&self) -> bool {
        if !self.is_async_moving_due() {
            return false;
        }
        self.moving_frames.set(0);
        true
    }

    // Notes the end of a frame whose scene moved: whether `demanded` builds
    // have waited long enough without a still frame for the next build to run.
    #[cfg(test)]
    pub(crate) fn waited_out(&self, demanded: bool) -> bool {
        if !demanded {
            self.reset_moving();
            return false;
        }
        let target = if self.steady_moving.get() {
            MOVING_FOLLOWUP_FRAMES
        } else {
            MOVING_FRAMES_PER_BUILD
        };
        let frames = self.moving_frames.get().saturating_add(1);
        self.moving_frames.set(frames);
        if frames >= target {
            self.steady_moving.set(true);
            true
        } else {
            false
        }
    }

    // A build run outside frame execution: an empty submit places the fence
    // that tells when the GPU process has linked it, without blocking any frame.
    pub(crate) fn built_between_frames(&self, queue: &wgpu::Queue) {
        self.built();
        crate::frame_graph::submit_nothing::submit_nothing(queue);
        self.watch(queue);
    }

    // Called after a frame that submitted nothing, as one that keeps the
    // stand-ins of the frame before: for a build it ran, an empty submit
    // places the fence, and while a build is in flight a poll does the
    // maintenance that no submit does then.
    pub(crate) fn watch_unsubmitted(&self, device: &wgpu::Device, queue: &wgpu::Queue) {
        if self.watch.get() {
            crate::frame_graph::submit_nothing::submit_nothing(queue);
        } else if !self.may_build() && device.poll(wgpu::PollType::Poll).is_err() {
            log::debug!("[pipeline-compiler] the poll for the last paced build failed");
        }
        self.watch(queue);
    }

    // Called after a submit: once the GPU has done the work submitted so far,
    // a later poll or submit lets the next build or link read run.
    pub(crate) fn watch(&self, queue: &wgpu::Queue) {
        if self.watch.replace(false) {
            let in_flight = Arc::clone(&self.in_flight);
            queue.on_submitted_work_done(move || {
                in_flight.store(false, Ordering::Release);
            });
        }
    }
}

// On the web, the frame drawn while none has shown whole yet, and the builds
// it holds back to its end.
#[cfg(target_arch = "wasm32")]
#[derive(Default)]
pub(super) struct FirstFrame {
    pub(super) drawing: std::cell::Cell<bool>,
    pub(super) held: std::cell::RefCell<Vec<Job>>,
}

#[cfg(target_arch = "wasm32")]
#[expect(
    clippy::multiple_inherent_impl,
    reason = "web pacing separated from thread-pool compiler"
)]
impl PipelineCompiler {
    // Records frame-end motion without running compiles or reading GL links
    // inside `encode_frame`. Costs a single cell check when nothing is pending.
    pub(super) fn end_frame_web(&self, scene_motion: SceneMotion, _device: &wgpu::Device) {
        if self.first_frame.drawing.replace(false) {
            let held = std::mem::take(&mut *self.first_frame.held.borrow_mut());
            if !held.is_empty() {
                let mut jobs = self.background_warm_ups.jobs.borrow_mut();
                for job in held {
                    if jobs.len() >= MAX_QUEUED_WARM_UPS {
                        drop(jobs.pop_front());
                    }
                    jobs.push_back(job);
                }
            }
        }
        let demanded = self.demanded_jobs.get();
        if demanded == 0 && self.warm_up_jobs.get() == 0 && !self.unread_link.get() {
            return;
        }
        self.last_motion.set(scene_motion);
        if demanded > 0 {
            self.frame.set(self.frame.get().wrapping_add(1));
        }
        match scene_motion {
            SceneMotion::Still | SceneMotion::Held => self.paced_landing.reset_moving(),
            SceneMotion::Moving => {
                if demanded > 0 {
                    self.paced_landing.note_moving_frame();
                } else {
                    self.paced_landing.reset_moving();
                }
            }
        }
    }

    // Fast check called after every frame to decide whether `IdleWork` needs a
    // post-frame turn on a moving scene. Costs only cell reads when idle.
    pub(crate) fn has_pending_moving_builds(&self, device: &wgpu::Device) -> bool {
        if self.last_motion.get() == SceneMotion::Held {
            return false;
        }
        if self.unread_link.get()
            || self.paced_async_in_flight.get()
            || !self.paced_landing.may_build()
        {
            return true;
        }
        if self.demanded_jobs.get() == 0 {
            return false;
        }
        if device.serializes_background_compiles() || device.has_parallel_shader_compile() {
            self.paced_landing.is_async_moving_due()
        } else {
            self.paced_landing.is_moving_due()
        }
    }

    fn pop_web(&self, role: WorkerRole) -> Option<(Job, bool)> {
        let active_frame = self.frame.get();
        let mut queues = self.paced.borrow_mut();
        let (next, _) = queues.next(role, active_frame);
        self.demanded_jobs.set(queues.demanded.len());
        self.warm_up_jobs.set(queues.warm_up.len());
        next
    }

    fn prune_stale_web(&self) {
        if self.demanded_jobs.get() == 0 {
            return;
        }
        let active_frame = self.frame.get();
        let mut queues = self.paced.borrow_mut();
        queues.prune_stale(active_frame);
        self.demanded_jobs.set(queues.demanded.len());
    }

    fn has_queued_paced(&self) -> bool {
        self.demanded_jobs.get() > 0 || self.warm_up_jobs.get() > 0
    }

    // Completes a non-parallel WebGL program link outside frame execution.
    // Returns `Some(true)` if a demanded link landed, `Some(false)` if a
    // warm-up or empty link finished, and `None` if no link was unread.
    fn finish_non_parallel_link(&self, device: &wgpu::Device) -> Option<bool> {
        if !self.unread_link.get() {
            return None;
        }
        let links = device.read_program_links();
        self.unread_link.set(false);
        let was_demanded = self.unread_link_was_demanded.replace(false);
        let landed_demanded = links.read > 0 && was_demanded;
        if landed_demanded {
            self.note_landing();
        }
        Some(landed_demanded)
    }

    // Advances paced builds and link completion reads outside frame execution
    // after a moving frame has presented.
    pub(crate) fn step_moving_builds(&self, device: &wgpu::Device, queue: &wgpu::Queue) -> bool {
        if self.last_motion.get() == SceneMotion::Held {
            self.paced_landing.reset_moving();
            return false;
        }
        if device.serializes_background_compiles() {
            return self.step_moving_serialized_webgpu(device);
        }
        if device.has_parallel_shader_compile() {
            return self.step_moving_parallel_gl(device);
        }
        drop(device.poll(wgpu::PollType::Poll));
        if !self.paced_landing.may_build() {
            return true;
        }
        self.prune_stale_web();
        if self.finish_non_parallel_link(device).is_some() {
            return self.has_pending_moving_builds(device);
        }
        if self.demanded_jobs.get() == 0 {
            self.paced_landing.reset_moving();
            return false;
        }
        if self.paced_landing.take_moving_turn()
            && let Some((job, is_demanded)) = self.pop_web(WorkerRole::DemandedOnly)
        {
            job();
            self.paced_landing.built_between_frames(queue);
            self.unread_link.set(true);
            self.unread_link_was_demanded.set(is_demanded);
            return true;
        }
        false
    }

    fn step_moving_serialized_webgpu(&self, device: &wgpu::Device) -> bool {
        if device.compiles_in_background() {
            return true;
        }
        if self.paced_async_in_flight.replace(false) {
            self.note_landing();
            return self.demanded_jobs.get() > 0;
        }
        self.prune_stale_web();
        if self.demanded_jobs.get() == 0 {
            self.paced_landing.reset_moving();
            return false;
        }
        if self.paced_landing.take_async_moving_turn()
            && let Some((job, _)) = self.pop_web(WorkerRole::DemandedOnly)
        {
            job();
            if device.compiles_in_background() {
                self.paced_async_in_flight.set(true);
                return true;
            }
            self.note_landing();
        }
        self.demanded_jobs.get() > 0
    }

    fn step_moving_parallel_gl(&self, device: &wgpu::Device) -> bool {
        let links = device.read_program_links();
        if links.read > 0 {
            self.note_landing();
        }
        self.prune_stale_web();
        if self.demanded_jobs.get() == 0 {
            self.paced_landing.reset_moving();
            return links.linking > 0;
        }
        if links.linking < MAX_PARALLEL_GL_LINKS
            && self.paced_landing.take_async_moving_turn()
            && let Some((job, _)) = self.pop_web(WorkerRole::DemandedOnly)
        {
            job();
            return true;
        }
        links.linking > 0 || self.demanded_jobs.get() > 0
    }

    // While the page draws no frames: advances paced builds and link reads
    // one step at a time, and on parallel WebGPU runs idle warm-ups.
    // Returns whether a build, a link read or a warm-up still waits.
    pub(crate) fn build_while_idle(&self, device: &wgpu::Device, queue: &wgpu::Queue) -> bool {
        self.paced_landing.reset_moving();
        if device.serializes_background_compiles() {
            return self.build_while_idle_serialized_webgpu(device);
        }
        if device.has_parallel_shader_compile() {
            return self.build_while_idle_parallel_gl(device);
        }
        drop(device.poll(wgpu::PollType::Poll));
        if !self.paced_landing.may_build() {
            return true;
        }
        self.prune_stale_web();
        if self.finish_non_parallel_link(device) == Some(true) {
            return self.has_queued_paced();
        }
        if let Some((job, is_demanded)) = self.pop_web(WorkerRole::Single) {
            job();
            self.paced_landing.built_between_frames(queue);
            self.unread_link.set(true);
            self.unread_link_was_demanded.set(is_demanded);
            return true;
        }
        self.build_while_idle_background_warm_ups(device)
    }

    fn build_while_idle_serialized_webgpu(&self, device: &wgpu::Device) -> bool {
        if device.compiles_in_background() {
            return true;
        }
        if self.paced_async_in_flight.replace(false) {
            self.note_landing();
            return self.has_queued_paced();
        }
        let role = if self.background_warm_ups.compiling_in_background.get() {
            WorkerRole::Single
        } else {
            WorkerRole::DemandedOnly
        };
        let Some((job, _)) = self.pop_web(role) else {
            return false;
        };
        job();
        if device.compiles_in_background() {
            self.paced_async_in_flight.set(true);
            return true;
        }
        self.note_landing();
        self.has_queued_paced()
    }

    fn build_while_idle_parallel_gl(&self, device: &wgpu::Device) -> bool {
        let links = device.read_program_links();
        if links.read > 0 {
            self.note_landing();
            return links.linking > 0 || self.has_queued_paced();
        }
        if links.linking < MAX_PARALLEL_GL_LINKS
            && let Some((job, _)) = self.pop_web(WorkerRole::Single)
        {
            job();
            return true;
        }
        links.linking > 0
    }

    fn build_while_idle_background_warm_ups(&self, device: &wgpu::Device) -> bool {
        let warm_ups = &self.background_warm_ups;
        if !warm_ups.compiling_in_background.get() {
            return false;
        }
        if let Some(module) = warm_ups.modules.borrow_mut().pop_front() {
            module();
            return true;
        }
        if warm_ups.jobs.borrow().is_empty() {
            return false;
        }
        if device.compiles_in_background() {
            return true;
        }
        if let Some(job) = warm_ups.jobs.borrow_mut().pop_front() {
            job();
        }
        true
    }
}
