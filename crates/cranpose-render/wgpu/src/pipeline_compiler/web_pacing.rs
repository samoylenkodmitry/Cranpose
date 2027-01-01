// Web pacing for pipeline builds: WebGL program links (both non-parallel and
// `KHR_parallel_shader_compile`), serialized WebGPU builds (WebKit / Safari),
// and idle warm-ups on parallel WebGPU.

use std::sync::{
    Arc,
    atomic::{AtomicU32, Ordering},
};

#[cfg(target_arch = "wasm32")]
use web_time::Instant;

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
    // At the end of frames and between them, a few at once at most (WebGL
    // and serialized WebGPU).
    Paced,
    // On parallel WebGPU, at first use until the browser compiles pipelines
    // in the background, then as `Paced`.
    PacedInBackground,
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
    // Whether the page records its first screen for later launches. Nobody sees
    // it move, so a demanded build waits for no still frame.
    recording: std::cell::Cell<bool>,
    // Whether the last build linked its programs although the page still held
    // some that it linked ahead.
    #[cfg(target_arch = "wasm32")]
    linked_anew: std::cell::Cell<bool>,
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
// per this many frames. A build of programs that the page linked ahead waits for
// none.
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

// The pipelines a browser builds beside the page's frames at once, on WebGL
// with `KHR_parallel_shader_compile` and on WebGPU: more of them take the
// threads that its frames need.
#[cfg(target_arch = "wasm32")]
const MAX_PARALLEL_BUILDS: usize = 4;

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

    pub(crate) fn begin_recording(&self) {
        self.recording.set(true);
    }

    // Notes the end of a frame whose scene moved: whether `demanded` builds
    // have waited `MOVING_FRAMES_PER_BUILD` such frames, so the next runs.
    pub(crate) fn waited_out(&self, demanded: bool) -> bool {
        let every = if self.recording.get() {
            1
        } else {
            MOVING_FRAMES_PER_BUILD
        };
        self.waited_out_after(demanded, every)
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

    // Whether the next build likely finds its programs among those that the page
    // linked ahead: it then holds no frame, so a moving scene waits for none.
    #[cfg(target_arch = "wasm32")]
    fn finds_linked(&self, device: &wgpu::Device) -> bool {
        !self.linked_anew.get() && device.programs_linked_ahead() > 0
    }

    // Runs a paced build. A frame that drew with its pipelines at once would wait
    // for their links, so they count as missing until `land_paced_build` read them.
    #[cfg(target_arch = "wasm32")]
    fn build(&self, job: Job, device: &wgpu::Device) {
        let ahead = device.programs_linked_ahead();
        job();
        device.defer_program_links();
        self.linked_anew
            .set(ahead > 0 && device.programs_linked_ahead() == ahead);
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

/// On the web, the frame drawn while none has shown whole yet, and the builds
/// it holds back to its end.
#[cfg(target_arch = "wasm32")]
#[derive(Default)]
pub(super) struct FirstFrame {
    pub(super) drawing: std::cell::Cell<bool>,
    pub(super) held: std::cell::RefCell<Vec<Job>>,
    // Whether the first frame that leaves out no draw is still to show.
    pub(super) awaits_picture: std::cell::Cell<bool>,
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
        if let Some(at_once) = self.builds_at_once(device) {
            if self.read_landed(device).linking < at_once
                && let Some(job) = self.next_beside_frames(scene_motion)
            {
                self.build_beside_frames(job, device);
                self.paced_landing.reset_moving();
            }
            return;
        }
        self.land_paced_build(device);
        let role = match scene_motion {
            SceneMotion::Still => Some(WorkerRole::Single),
            SceneMotion::Moving => {
                let demanded = !self.paced.borrow().demanded.is_empty();
                let waited = self.paced_landing.waited_out(demanded);
                (waited || demanded && self.paced_landing.finds_linked(device))
                    .then_some(WorkerRole::DemandedOnly)
            }
            SceneMotion::Held => None,
        };
        let paced = role
            .filter(|_| self.paced_landing.may_build())
            .and_then(|role| self.paced.borrow_mut().next(role, true));
        if let Some(job) = paced {
            self.paced_landing.build(job, device);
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

    // Whether the page's frames wait for a build: on WebGL without parallel
    // compile, and until a WebGPU browser compiles in the background.
    pub(super) fn frames_wait_for_builds(&self, device: &wgpu::Device) -> bool {
        if self.is_webgpu {
            !self.compiling_in_background.get()
        } else {
            !device.has_parallel_shader_compile()
        }
    }

    // How many builds run beside the page's frames at once. None where one
    // holds the browser's GPU process: a fence behind each paces those.
    fn builds_at_once(&self, device: &wgpu::Device) -> Option<usize> {
        let holds_page = self.frames_wait_for_builds(device);
        if self.is_webgpu && (holds_page || device.serializes_background_compiles()) {
            Some(1)
        } else {
            (!holds_page).then_some(MAX_PARALLEL_BUILDS)
        }
    }

    // Whether each build holds the browser's GPU process, so a screen that
    // needs several shows whole after their sum.
    #[cfg(feature = "gl-templates")]
    pub(crate) fn builds_hold_page(&self, device: &wgpu::Device) -> bool {
        self.builds == WebBuilds::Paced && self.builds_at_once(device).is_none()
    }

    // Whether a frame misses a program that no build was started for.
    #[cfg(feature = "gl-templates")]
    pub(crate) fn misses_programs(&self) -> bool {
        self.paced.borrow().demanded.misses()
    }

    // Reads which of the builds beside the page's frames landed since the
    // last call. A landing counts once, whoever reads it.
    pub(crate) fn read_landed(&self, device: &wgpu::Device) -> wgpu::ProgramLinks {
        let builds = device.read_program_links();
        if builds.read > 0 {
            self.note_landing();
        }
        builds
    }

    fn build_beside_frames(&self, job: Job, device: &wgpu::Device) {
        job();
        // Until a WebGPU browser compiles in the background, a build has
        // landed once it was made.
        if self.is_webgpu && !device.compiles_in_background() {
            self.note_landing();
        }
    }

    fn next_beside_frames(&self, scene_motion: SceneMotion) -> Option<Job> {
        let role = match scene_motion {
            SceneMotion::Still => Some(self.idle_role()),
            SceneMotion::Moving | SceneMotion::Held => {
                let demanded = !self.paced.borrow().demanded.is_empty();
                self.paced_landing
                    .waited_out_async(demanded)
                    .then_some(WorkerRole::DemandedOnly)
            }
        };
        role.and_then(|role| self.paced.borrow_mut().next(role, true))
    }

    // On WebGPU a warm-up waits until the browser compiles in the background:
    // until then, a build holds the page.
    fn idle_role(&self) -> WorkerRole {
        if !self.is_webgpu || self.compiling_in_background.get() {
            WorkerRole::Single
        } else {
            WorkerRole::DemandedOnly
        }
    }

    // While the page draws no frames: reads which builds landed, or starts
    // builds. The start of one takes the page's thread, 8-24 ms on a Huawei
    // Mate 20 X, so only the first may pass `deadline`. Returns whether one
    // still waits.
    pub(crate) fn build_while_idle(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        deadline: Instant,
    ) -> bool {
        if let Some(at_once) = self.builds_at_once(device) {
            let mut builds = self.read_landed(device);
            if builds.read > 0 {
                return builds.linking > 0 || !self.paced.borrow().is_empty();
            }
            let next = || self.paced.borrow_mut().next(self.idle_role(), true);
            while builds.linking < at_once
                && let Some(job) = next()
            {
                self.build_beside_frames(job, device);
                builds.linking += 1;
                if Instant::now() >= deadline {
                    break;
                }
            }
            return builds.linking > 0;
        }
        self.land_paced_build(device);
        if !self.paced_landing.may_build() {
            return true;
        }
        let paced = self.paced.borrow_mut().next(WorkerRole::Single, true);
        let builds = paced.is_some();
        if let Some(job) = paced {
            self.paced_landing.build(job, device);
            self.paced_landing.built_between_frames(queue);
        }
        builds
    }
}
