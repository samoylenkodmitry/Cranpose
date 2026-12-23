// Web pacing for pipeline builds: WebGL program links (both non-parallel and
// `KHR_parallel_shader_compile`), serialized WebGPU builds (WebKit / Safari),
// and idle warm-ups on parallel WebGPU.

#[cfg(target_arch = "wasm32")]
use std::collections::VecDeque;
use std::sync::{
    Arc,
    atomic::{AtomicU32, Ordering},
};

#[cfg(target_arch = "wasm32")]
use super::{Job, PipelineCompiler, WorkerRole};
#[cfg(target_arch = "wasm32")]
use crate::frame_packet::SceneMotion;

// How a web handle builds the pipelines queued on it.
#[cfg(target_arch = "wasm32")]
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum WebBuilds {
    // At their first use, or at the end of a frame that has not shown whole
    // yet.
    #[default]
    AtFirstUse,
    // One at a time between frames (WebGL and serialized WebGPU).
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

// On WebGL without parallel compile, the fences behind the last paced build
// that the browser's GPU process has not passed, what the next submit places
// one behind, whether the build's pipelines still count as missing, and the
// moving frames a demanded build has waited since the last build, and the
// frames in a row that changed nothing of the scene.
#[derive(Default)]
pub(crate) struct PacedLanding {
    fences: Arc<AtomicU32>,
    next_fence: std::cell::Cell<NextFence>,
    #[cfg(target_arch = "wasm32")]
    awaited: std::cell::Cell<bool>,
    moving_frames: std::cell::Cell<u32>,
    #[cfg(target_arch = "wasm32")]
    unchanged_frames: std::cell::Cell<u32>,
}

// What a paced build still lacks a fence behind.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum NextFence {
    #[default]
    Nothing,
    // The build itself.
    Build,
    // The first frame sent behind the build. It may be the first to draw with
    // the build before, which some drivers compile at that draw: the read of
    // this build's link would wait for it.
    FrameBehind,
}

// The moving frames a demanded paced build waits for a still one at most on
// non-parallel WebGL: a scene that never stands still gets its pipelines one
// per this many frames.
pub(crate) const MOVING_FRAMES_PER_BUILD: u32 = 60;

// Moving-frame stride for backends whose build starts an asynchronous compile
// or background link (serialized WebGPU or parallel-compile WebGL2).
#[cfg(target_arch = "wasm32")]
const MOVING_FRAMES_PER_ASYNC_BUILD: u32 = 2;

// The frames in a row without a change after which an app that still asks for
// frames, as while a finger rests, stands still. An animation that changes the
// scene every few frames of a fast display leaves fewer between two changes.
#[cfg(target_arch = "wasm32")]
const UNCHANGED_FRAMES_AT_REST: u32 = 10;

// Concurrent background GL program links on contexts supporting
// `KHR_parallel_shader_compile`, keeping each main-thread step to one link.
#[cfg(target_arch = "wasm32")]
const MAX_PARALLEL_GL_LINKS: usize = 4;

impl PacedLanding {
    pub(crate) fn may_build(&self) -> bool {
        self.next_fence.get() != NextFence::Build && self.fences.load(Ordering::Acquire) == 0
    }

    pub(crate) fn built(&self) {
        self.next_fence.set(NextFence::Build);
        #[cfg(target_arch = "wasm32")]
        self.awaited.set(true);
        self.moving_frames.set(0);
    }

    #[cfg(target_arch = "wasm32")]
    pub(super) fn reset_moving(&self) {
        self.moving_frames.set(0);
    }

    // Notes the end of a frame whose scene moved: whether `demanded` builds
    // have waited `MOVING_FRAMES_PER_BUILD` such frames, so the next runs.
    pub(crate) fn waited_out(&self, demanded: bool) -> bool {
        self.waited_out_after(demanded, MOVING_FRAMES_PER_BUILD)
    }

    #[cfg(target_arch = "wasm32")]
    pub(super) fn waited_out_async(&self, demanded: bool) -> bool {
        self.waited_out_after(demanded, MOVING_FRAMES_PER_ASYNC_BUILD)
    }

    fn waited_out_after(&self, demanded: bool, every: u32) -> bool {
        let frames = if demanded {
            self.moving_frames.get() + 1
        } else {
            0
        };
        self.moving_frames.set(frames);
        frames >= every
    }

    // A build run while the page draws no frames: an empty submit places the
    // fence that tells when the GPU process has linked it, which no frame's
    // submit does now.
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
        if self.next_fence.get() == NextFence::Build {
            crate::frame_graph::submit_nothing::submit_nothing(queue);
            self.watch(queue);
        } else if !self.may_build() && device.poll(wgpu::PollType::Poll).is_err() {
            log::debug!("[pipeline-compiler] the poll for the last paced build failed");
        }
    }

    // Called after a submit: once the GPU has done the work submitted so far,
    // a later submit's maintenance lets the next build run.
    pub(crate) fn watch(&self, queue: &wgpu::Queue) {
        let behind = match self.next_fence.get() {
            NextFence::Nothing => return,
            NextFence::Build => NextFence::FrameBehind,
            NextFence::FrameBehind => NextFence::Nothing,
        };
        self.next_fence.set(behind);
        self.fences.fetch_add(1, Ordering::AcqRel);
        let fences = Arc::clone(&self.fences);
        queue.on_submitted_work_done(move || {
            fences.fetch_sub(1, Ordering::AcqRel);
        });
    }
}

// Runs a paced build. A frame that drew with its pipelines at once would wait
// for their links, so they count as missing until `land_paced_build` read them.
#[cfg(target_arch = "wasm32")]
fn build_deferred(job: Job, device: &wgpu::Device) {
    job();
    device.defer_program_links();
}

/// On the web, the frame drawn while none has shown whole yet, and the builds
/// it holds back to its end.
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
    // Ends a frame that changed nothing and submits nothing: `Moving` turns to
    // `Still` once enough of them came in a row.
    pub(crate) fn end_unchanged_frame(
        &self,
        mut scene_motion: SceneMotion,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) {
        let unchanged = &self.paced_landing.unchanged_frames;
        unchanged.set(unchanged.get().saturating_add(1));
        if scene_motion == SceneMotion::Moving && unchanged.get() >= UNCHANGED_FRAMES_AT_REST {
            scene_motion = SceneMotion::Still;
        }
        self.end_frame_web(scene_motion, device);
        self.watch_paced_landing_unsubmitted(device, queue);
    }

    pub(super) fn end_drawn_frame(&self, scene_motion: SceneMotion, device: &wgpu::Device) {
        if scene_motion != SceneMotion::Still {
            self.paced_landing.unchanged_frames.set(0);
        }
        self.end_frame_web(scene_motion, device);
    }

    fn end_frame_web(&self, scene_motion: SceneMotion, device: &wgpu::Device) {
        if self.first_frame.drawing.replace(false) {
            let held = std::mem::take(&mut *self.first_frame.held.borrow_mut());
            for job in held {
                job();
            }
        }
        if device.serializes_background_compiles() {
            if self.paced_async_in_flight.get() && !device.compiles_in_background() {
                self.paced_async_in_flight.set(false);
                self.note_landing();
            }
            if !device.compiles_in_background()
                && let Some(job) = self.next_async_paced(
                    scene_motion,
                    self.background_warm_ups.compiling_in_background.get(),
                )
            {
                job();
                self.paced_landing.reset_moving();
                if device.compiles_in_background() {
                    self.paced_async_in_flight.set(true);
                } else {
                    self.note_landing();
                }
            }
            return;
        }
        if device.has_parallel_shader_compile() {
            let links = device.read_program_links();
            if links.read > 0 {
                self.note_landing();
            }
            if links.linking < MAX_PARALLEL_GL_LINKS
                && let Some(job) = self.next_async_paced(scene_motion, true)
            {
                job();
                self.paced_landing.reset_moving();
            }
            return;
        }
        self.land_paced_build(device);
        let role = match scene_motion {
            SceneMotion::Still => Some(WorkerRole::Single),
            SceneMotion::Moving => {
                let demanded = !self.paced.borrow().demanded.is_empty();
                self.paced_landing
                    .waited_out(demanded)
                    .then_some(WorkerRole::DemandedOnly)
            }
            SceneMotion::Held => None,
        };
        let paced = role
            .filter(|_| self.paced_landing.may_build())
            .and_then(|role| self.paced.borrow_mut().next(role, true));
        if let Some(job) = paced {
            build_deferred(job, device);
            self.paced_landing.built();
        }
    }

    // On WebGL without parallel compile, once the GPU process has linked the
    // last paced build: reads the link, which waits for the reply alone. The
    // next frame then draws with the build's pipelines in place of the
    // stand-ins.
    pub(crate) fn land_paced_build(&self, device: &wgpu::Device) {
        if !self.paced_landing.awaited.get() {
            return;
        }
        if !self.paced_landing.may_build() {
            // A submit tells of the landing too, but the frame that starts
            // now would see it one frame late.
            let _ = device.poll(wgpu::PollType::Poll);
        }
        if self.paced_landing.may_build() {
            self.paced_landing.awaited.set(false);
            self.paced_landing.next_fence.set(NextFence::Nothing);
            device.read_program_links();
            self.note_landing();
        }
    }

    fn next_async_paced(&self, scene_motion: SceneMotion, allow_warm_ups: bool) -> Option<Job> {
        let role = match scene_motion {
            SceneMotion::Still => Some(if allow_warm_ups {
                WorkerRole::Single
            } else {
                WorkerRole::DemandedOnly
            }),
            SceneMotion::Moving | SceneMotion::Held => {
                let demanded = !self.paced.borrow().demanded.is_empty();
                self.paced_landing
                    .waited_out_async(demanded)
                    .then_some(WorkerRole::DemandedOnly)
            }
        };
        role.and_then(|role| self.paced.borrow_mut().next(role, true))
    }

    // While the page draws no frames: advances paced builds and link reads
    // one step at a time, and on parallel WebGPU runs idle warm-ups.
    // Returns whether a build, a link read or a warm-up still waits.
    pub(crate) fn build_while_idle(&self, device: &wgpu::Device, queue: &wgpu::Queue) -> bool {
        if device.serializes_background_compiles() {
            return self.build_while_idle_serialized_webgpu(device);
        }
        if device.has_parallel_shader_compile() {
            return self.build_while_idle_parallel_gl(device);
        }
        self.land_paced_build(device);
        if !self.paced_landing.may_build() {
            return true;
        }
        if let Some(job) = self.paced.borrow_mut().next(WorkerRole::Single, true) {
            build_deferred(job, device);
            self.paced_landing.built_between_frames(queue);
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
            return !self.paced.borrow().is_empty();
        }
        let role = if self.background_warm_ups.compiling_in_background.get() {
            WorkerRole::Single
        } else {
            WorkerRole::DemandedOnly
        };
        let Some(job) = self.paced.borrow_mut().next(role, true) else {
            return false;
        };
        job();
        if device.compiles_in_background() {
            self.paced_async_in_flight.set(true);
            return true;
        }
        self.note_landing();
        !self.paced.borrow().is_empty()
    }

    fn build_while_idle_parallel_gl(&self, device: &wgpu::Device) -> bool {
        let links = device.read_program_links();
        if links.read > 0 {
            self.note_landing();
            return links.linking > 0 || !self.paced.borrow().is_empty();
        }
        if links.linking < MAX_PARALLEL_GL_LINKS
            && let Some(job) = self.paced.borrow_mut().next(WorkerRole::Single, true)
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
