#[cfg(feature = "test-support")]
use std::sync::mpsc::Receiver;
use std::{
    sync::{
        Arc, Mutex, OnceLock, PoisonError,
        atomic::{AtomicBool, AtomicI32, AtomicU64, Ordering},
        mpsc::SyncSender,
    },
    time::Duration,
};

use web_time::Instant;

#[cfg(feature = "test-support")]
use crate::{TestImages, test_target::TestTarget};
use crate::{
    frame_packet::{CancelReason, FramePacket, PresentOutcome, PresentTimings, RenderReturns},
    gpu_target::GpuRendererInit,
    present_queue::{PresentReceiver, PresentSender, TryRecvError, TrySendError},
    render::{FrameOutput, FrameSubmit, GpuRenderer, frame_history},
};

// The image a present thread's frame draws into: the surface's next image,
// or one of a test swapchain.
enum PresentImage {
    Surface(wgpu::SurfaceTexture),
    // The image of the test swapchain at this place.
    #[cfg(feature = "test-support")]
    Test(usize),
}

pub(crate) type PresentWaker = Arc<dyn Fn() + Send + Sync>;

pub(crate) type PresentClock = Arc<dyn Fn() -> i64 + Send + Sync>;

pub(crate) type BoxedPresentObserver = Box<dyn crate::PresentObserver>;

pub(crate) const CONTROL_ACK_TIMEOUT: Duration = Duration::from_secs(5);

pub(crate) struct PresentRuntimeInit {
    pub(crate) gpu: GpuRendererInit,
    pub(crate) memory_budget: crate::GpuMemoryBudget,
    pub(crate) clock: Option<PresentClock>,
    pub(crate) observer: Option<BoxedPresentObserver>,
}

pub(crate) enum PresentControl {
    SetMemoryBudget(crate::GpuMemoryBudget),
    RemoveNodes(Vec<cranpose_core::NodeId>),
    // Nothing waits for it: packets sent after it run on the new surface.
    ReplaceSurface {
        surface: wgpu::Surface<'static>,
        config: wgpu::SurfaceConfiguration,
        surface_epoch: u64,
    },
    // Answers `ack`, when there is one, once the surface took `config`.
    Reconfigure {
        config: wgpu::SurfaceConfiguration,
        surface_epoch: u64,
        ack: Option<SyncSender<()>>,
    },
    DropSurface {
        // Hears that the surface is gone.
        dropped: Option<SyncSender<()>>,
    },
    // Takes a surface another renderer presented to, configured as `config`
    // already: it keeps showing that renderer's last frame until this
    // thread presents the next one.
    AdoptSurface {
        surface: wgpu::Surface<'static>,
        config: wgpu::SurfaceConfiguration,
        surface_epoch: u64,
    },
    // Hands the surface back, configured as it is, for another renderer to
    // present to; none when the thread has none.
    ReturnSurface {
        reply: SyncSender<Option<wgpu::Surface<'static>>>,
    },
    // Draws the frames into a test target, a new surface of `surface_epoch`.
    #[cfg(feature = "test-support")]
    AttachOffscreenTargetForTests {
        width: u32,
        height: u32,
        images: TestImages,
        surface_epoch: u64,
        ack: SyncSender<()>,
    },
    // Holds the thread at `point` of the next frame, answering `held`,
    // until `release` hangs up.
    #[cfg(feature = "test-support")]
    HoldNextFrameForTests {
        point: crate::present_thread::HoldPoint,
        held: SyncSender<()>,
        release: Receiver<()>,
    },
    Shutdown,
}

pub(crate) enum PresentMsg {
    Control(PresentControl),
    Packet(FramePacket),
    Warm(WarmFrame),
}

// A frame of the scene a thread that takes a window next draws into an
// image of its own, configured as the window's surface is: its renderer
// builds what the window's frames draw with before the window is its.
pub(crate) struct WarmFrame {
    pub(crate) packet: FramePacket,
    pub(crate) config: wgpu::SurfaceConfiguration,
}

#[derive(Default)]
pub(crate) struct PresentStatus {
    pub(crate) last_frame_stats: Mutex<Option<crate::gpu_stats::FrameStatsSnapshot>>,
    pub(crate) needs_frame_warmup: AtomicBool,
    // When a fill the fresh fill limit held back may be drawn.
    pub(crate) fill_due: Mutex<Option<Instant>>,
    /// Whether the last frame drew a placeholder for an effect whose
    /// pipelines compile.
    pub(crate) drew_placeholder: AtomicBool,
    // Whether the GPU paints an effect that the page waits for.
    pub(crate) paints: AtomicBool,
    // The renderer's compiler account, to tell whether pipelines a
    // placeholder waits for still compile.
    pub(crate) landing: OnceLock<Arc<crate::pipeline_compiler::Landing>>,
    pub(crate) compiler: OnceLock<crate::pipeline_compiler::PipelineCompiler>,
    pub(crate) has_persist_watcher: AtomicBool,
    pub(crate) pending_background_work: AtomicBool,
    pub(crate) presented_frames: AtomicU64,
    /// Frames handed back to the producer, whatever their outcome.
    pub(crate) returned_frames: AtomicU64,
    pub(crate) placeholder_frames: AtomicU64,
    pub(crate) last_present_outcome: AtomicU64,
    pub(crate) last_error_frame: AtomicU64,
    pub(crate) render_damage_allocations: AtomicU64,
    /// The present thread's OS id once it has started, `0` before.
    pub(crate) thread_id: AtomicI32,
    // Surfaces of an epoch below this one belong to windows the platform
    // took back: the thread draws and presents nothing more into them.
    first_live_surface_epoch: AtomicU64,
    // Whether the thread presents into its surface's window or configures
    // it right now.
    window_in_use: AtomicBool,
}

impl PresentStatus {
    // Whether the producer must draw another frame for the renderer: the
    // present thread's account of its last frame, or a pipeline that landed
    // for a placeholder since. The present thread reads the landing before
    // it writes its account, so a pipeline that lands in between is only in
    // the landing, and the app it woke reads it there.
    pub(crate) fn warmup_due(&self) -> bool {
        self.needs_frame_warmup.load(Ordering::Relaxed) || self.warmup_draws()
    }

    // Whether that frame draws a pipeline that landed or a fill held back.
    pub(crate) fn warmup_draws(&self) -> bool {
        self.landing_is(crate::pipeline_compiler::Landing::landed)
            || self.warmup_due_in() == Some(Duration::ZERO)
    }

    // How long until a fill the fresh fill limit held back may be drawn.
    pub(crate) fn warmup_due_in(&self) -> Option<Duration> {
        let due = *self.fill_due.lock().unwrap_or_else(PoisonError::into_inner);
        due.map(|due| due.saturating_duration_since(Instant::now()))
    }

    // Whether the renderer's compiler account says `ask`.
    pub(crate) fn landing_is(&self, ask: fn(&crate::pipeline_compiler::Landing) -> bool) -> bool {
        self.landing.get().is_some_and(|landing| ask(landing))
    }

    // Takes back from the thread every surface of an epoch before
    // `surface_epoch`, ahead of the controls and frames it has yet to read,
    // and returns once the thread uses none of their windows: it waits out
    // at most the one present or configuration in flight. The mark and
    // `window_in_use` are sequentially consistent on both sides, so either
    // this side sees the window in use or the thread sees the mark.
    pub(crate) fn terminate_surfaces_before(&self, surface_epoch: u64) {
        self.first_live_surface_epoch
            .fetch_max(surface_epoch, Ordering::SeqCst);
        while self.window_in_use.load(Ordering::SeqCst) {
            std::thread::yield_now();
        }
    }

    fn is_terminated(&self, surface_epoch: u64) -> bool {
        surface_epoch < self.first_live_surface_epoch.load(Ordering::Acquire)
    }

    // Marks the window of the surface of `surface_epoch` in use for one
    // present or configuration, unless the platform took it back: false
    // then, and the window is not to be used.
    fn enter_window(&self, surface_epoch: u64) -> bool {
        self.window_in_use.store(true, Ordering::SeqCst);
        let live = surface_epoch >= self.first_live_surface_epoch.load(Ordering::SeqCst);
        if !live {
            self.window_in_use.store(false, Ordering::SeqCst);
        }
        live
    }

    fn leave_window(&self) {
        self.window_in_use.store(false, Ordering::Release);
    }

    pub(crate) fn has_pending_background_work(&self) -> bool {
        self.pending_background_work.load(Ordering::Acquire)
    }

    pub(crate) fn start_pending_background_work(&self) {
        self.pending_background_work.store(false, Ordering::Release);
        let worker_alive = self
            .compiler
            .get()
            .is_some_and(crate::pipeline_compiler::PipelineCompiler::start_pending_off_frame);
        if !worker_alive
            && self.has_persist_watcher.load(Ordering::Acquire)
            && crate::pipeline_persist::has_dirty_dormant()
        {
            crate::pipeline_persist::activate_dormant_off_frame();
        }
    }
}

pub(crate) fn encode_present_outcome(outcome: PresentOutcome, frame_id: u64) -> u64 {
    let code: u64 = match outcome {
        PresentOutcome::NotRun => 0,
        PresentOutcome::Presented => 1,
        PresentOutcome::Cancelled(CancelReason::RendererEpoch) => 2,
        PresentOutcome::Cancelled(CancelReason::SurfaceEpoch) => 3,
        PresentOutcome::Cancelled(CancelReason::Viewport) => 4,
        PresentOutcome::Cancelled(CancelReason::SurfaceUnavailable) => 5,
        PresentOutcome::Cancelled(CancelReason::DeviceError) => 6,
        PresentOutcome::Unchanged => 7,
        PresentOutcome::Cancelled(CancelReason::NeedsWhole) => 8,
        PresentOutcome::Cancelled(CancelReason::DeviceLost) => 9,
        PresentOutcome::Cancelled(CancelReason::SubmitQueueFull) => 10,
        PresentOutcome::Cancelled(CancelReason::UploadsBehind) => 11,
    };
    (frame_id << 8) | code
}

// Hands `answer` to the caller that waits on `reply`; a caller that stopped
// waiting finds nothing.
pub(crate) fn answer<T>(reply: &SyncSender<T>, answer: T) {
    if reply.send(answer).is_err() {
        log::debug!("[present-runtime] the caller stopped waiting for its answer");
    }
}

pub(crate) struct PresentState {
    gpu_renderer: GpuRenderer,
    submit: FrameSubmit,
    device: Arc<wgpu::Device>,
    // The image a packet the renderer refused left undrawn: the next packet
    // draws into it, as presenting it would show the frame it held.
    undrawn: Option<PresentImage>,
    surface: Option<wgpu::Surface<'static>>,
    config: Option<wgpu::SurfaceConfiguration>,
    // The image warm frames draw into, until the thread takes a surface.
    warm_image: Option<wgpu::Texture>,
    #[cfg(feature = "test-support")]
    test_target: Option<TestTarget>,
    #[cfg(feature = "test-support")]
    frame_hold: Option<(
        crate::present_thread::HoldPoint,
        SyncSender<()>,
        Receiver<()>,
    )>,
    start_workers_after_placeholder: bool,
    renderer_epoch: u64,
    surface_epoch: u64,
    waiting_packet: Option<FramePacket>,
    returns_tx: PresentSender<RenderReturns>,
    status: Arc<PresentStatus>,
    waker: PresentWaker,
    clock: Option<PresentClock>,
    observer: Option<BoxedPresentObserver>,
}

impl PresentState {
    pub(crate) fn new(
        init: PresentRuntimeInit,
        returns_tx: PresentSender<RenderReturns>,
        status: Arc<PresentStatus>,
        waker: PresentWaker,
    ) -> Self {
        let PresentRuntimeInit {
            gpu,
            memory_budget,
            clock,
            observer,
        } = init;
        let device = Arc::clone(&gpu.target.device);
        let defer_startup_workers = matches!(
            gpu.startup_workers,
            crate::gpu_target::StartupWorkers::AfterPlaceholder
        );
        let renderer_epoch = gpu.renderer_epoch;
        let mut submit = FrameSubmit::new(&gpu);
        let mut gpu_renderer = GpuRenderer::new(gpu);
        gpu_renderer.set_memory_budget(memory_budget, &mut submit.executor);
        if let Some(landing) = gpu_renderer.pipelines.landing() {
            let _: &Arc<crate::pipeline_compiler::Landing> = status.landing.get_or_init(|| landing);
        }
        let _: &crate::pipeline_compiler::PipelineCompiler = status
            .compiler
            .get_or_init(|| gpu_renderer.pipelines.compiler.clone());
        status.has_persist_watcher.store(
            gpu_renderer.pipelines.device_cache.has_watcher(),
            Ordering::Release,
        );
        // The landing tells the app the frame is due: the present thread
        // alone writes its account.
        gpu_renderer.pipelines.wake_on_landing(Box::new({
            let waker = Arc::clone(&waker);
            move || waker()
        }));
        let start_workers_after_placeholder = if gpu_renderer.pipelines.needs_background_start() {
            if defer_startup_workers {
                true
            } else {
                status
                    .pending_background_work
                    .store(true, Ordering::Release);
                waker();
                false
            }
        } else {
            false
        };
        Self {
            gpu_renderer,
            submit,
            device,
            undrawn: None,
            surface: None,
            config: None,
            warm_image: None,
            #[cfg(feature = "test-support")]
            test_target: None,
            #[cfg(feature = "test-support")]
            frame_hold: None,
            start_workers_after_placeholder,
            renderer_epoch,
            surface_epoch: 0,
            waiting_packet: None,
            returns_tx,
            status,
            waker,
            clock,
            observer,
        }
    }

    fn start_deferred_startup_workers(&mut self) {
        if self.start_workers_after_placeholder {
            self.start_workers_after_placeholder = false;
            self.status.start_pending_background_work();
        }
    }

    pub(crate) fn run(mut self, rx: PresentReceiver<PresentMsg>) {
        loop {
            let msg = if self.waiting_packet.is_some() {
                match rx.try_recv() {
                    Ok(msg) => Some(msg),
                    Err(TryRecvError::Empty) => None,
                    Err(TryRecvError::Disconnected) => break,
                }
            } else {
                match rx.recv() {
                    Some(msg) => Some(msg),
                    None => break,
                }
            };
            match msg {
                Some(msg) => {
                    if !self.run_once(msg) {
                        break;
                    }
                }
                None => self.consume_waiting(),
            }
        }
    }

    pub(crate) fn run_once(&mut self, msg: PresentMsg) -> bool {
        crate::apple_pool::drain_after(|| match msg {
            PresentMsg::Control(control) => self.handle_control(control),
            PresentMsg::Packet(packet) => {
                self.start_deferred_startup_workers();
                if self.waiting_packet.is_some() {
                    self.consume_waiting();
                }
                self.waiting_packet = Some(packet);
                true
            }
            PresentMsg::Warm(warm) => {
                self.draw_warm_frame(warm);
                self.start_deferred_startup_workers();
                true
            }
        })
    }

    #[cfg(feature = "test-support")]
    pub(crate) fn has_waiting_packet(&self) -> bool {
        self.waiting_packet.is_some()
    }

    pub(crate) fn consume_waiting(&mut self) {
        if let Some(packet) = self.waiting_packet.take() {
            crate::apple_pool::drain_after(|| self.consume_packet(packet));
        }
    }

    fn handle_control(&mut self, control: PresentControl) -> bool {
        match control {
            PresentControl::SetMemoryBudget(budget) => {
                self.gpu_renderer
                    .set_memory_budget(budget, &mut self.submit.executor);
                true
            }
            PresentControl::RemoveNodes(nodes) => {
                self.gpu_renderer
                    .remove_nodes(&nodes, &mut self.submit.executor);
                true
            }
            #[cfg(feature = "test-support")]
            PresentControl::HoldNextFrameForTests {
                point,
                held,
                release,
            } => {
                self.frame_hold = Some((point, held, release));
                true
            }
            other => self.handle_surface_control(other),
        }
    }

    fn handle_surface_control(&mut self, control: PresentControl) -> bool {
        // Each control changes the surface: an image a refused packet left
        // undrawn goes back unshown first.
        self.undrawn = None;
        match control {
            PresentControl::SetMemoryBudget(_) | PresentControl::RemoveNodes(_) => return true,
            #[cfg(feature = "test-support")]
            PresentControl::HoldNextFrameForTests { .. } => return true,
            PresentControl::ReplaceSurface {
                surface,
                config,
                surface_epoch,
            } => {
                self.surface_epoch = surface_epoch;
                self.cancel_waiting(CancelReason::SurfaceEpoch);
                #[cfg(feature = "test-support")]
                {
                    self.test_target = None;
                }
                if self.status.enter_window(self.surface_epoch) {
                    surface.configure(&self.device, &config);
                    self.status.leave_window();
                    self.surface = Some(surface);
                    self.config = Some(config);
                    self.present_placeholder_frame();
                    self.start_deferred_startup_workers();
                } else {
                    // The window went before the thread took its surface:
                    // the surface goes unconfigured.
                    self.surface = None;
                    self.config = None;
                    self.start_deferred_startup_workers();
                }
            }
            PresentControl::Reconfigure {
                config,
                surface_epoch,
                ack,
            } => {
                self.surface_epoch = surface_epoch;
                self.cancel_waiting(CancelReason::SurfaceEpoch);
                self.reconfigure(&config);
                #[cfg(feature = "test-support")]
                if let Some(test) = self.test_target.as_mut() {
                    test.size = (config.width, config.height);
                }
                self.config = Some(config);
                if let Some(ack) = &ack {
                    answer(ack, ());
                }
            }
            PresentControl::DropSurface { dropped } => {
                self.cancel_waiting(CancelReason::SurfaceUnavailable);
                self.surface = None;
                self.config = None;
                #[cfg(feature = "test-support")]
                {
                    self.test_target = None;
                }
                if let Some(dropped) = &dropped {
                    answer(dropped, ());
                }
                self.start_deferred_startup_workers();
            }
            PresentControl::AdoptSurface {
                surface,
                config,
                surface_epoch,
            } => {
                self.surface_epoch = surface_epoch;
                self.cancel_waiting(CancelReason::SurfaceEpoch);
                self.surface = Some(surface);
                self.config = Some(config);
                self.warm_image = None;
                self.start_deferred_startup_workers();
            }
            PresentControl::ReturnSurface { reply } => {
                self.cancel_waiting(CancelReason::SurfaceUnavailable);
                self.config = None;
                answer(&reply, self.surface.take());
                self.start_deferred_startup_workers();
                (self.waker)();
            }
            #[cfg(feature = "test-support")]
            PresentControl::AttachOffscreenTargetForTests {
                width,
                height,
                images,
                surface_epoch,
                ack,
            } => {
                self.surface_epoch = surface_epoch;
                self.attach_offscreen((width, height), images);
                answer(&ack, ());
            }
            PresentControl::Shutdown => {
                self.cancel_waiting(CancelReason::SurfaceUnavailable);
                return false;
            }
        }
        true
    }

    // Draws the frames into a test target of `size` that hands out `images`
    // in place of a surface.
    #[cfg(feature = "test-support")]
    fn attach_offscreen(&mut self, size: (u32, u32), images: TestImages) {
        self.cancel_waiting(CancelReason::SurfaceEpoch);
        self.surface = None;
        self.config = None;
        let format = self.gpu_renderer.surface_format();
        self.test_target = Some(TestTarget::new(&self.device, format, size, images));
        self.present_placeholder_frame();
        self.start_deferred_startup_workers();
    }

    fn validate(&self, packet: &FramePacket) -> Option<CancelReason> {
        if packet.renderer_epoch != self.renderer_epoch {
            Some(CancelReason::RendererEpoch)
        } else if packet.surface_epoch != self.surface_epoch {
            Some(CancelReason::SurfaceEpoch)
        } else if self.surface_terminated() {
            Some(CancelReason::SurfaceUnavailable)
        } else if let Some((width, height)) = self.target_size() {
            (packet.viewport != (width, height)).then_some(CancelReason::Viewport)
        } else {
            Some(CancelReason::SurfaceUnavailable)
        }
    }

    fn target_size(&self) -> Option<(u32, u32)> {
        if self.surface.is_some() {
            return self
                .config
                .as_ref()
                .map(|config| (config.width, config.height));
        }
        #[cfg(feature = "test-support")]
        if let Some(test) = &self.test_target {
            return Some(test.size);
        }
        None
    }

    fn cancel_waiting(&mut self, fallback: CancelReason) {
        if let Some(packet) = self.waiting_packet.take() {
            let reason = self.validate(&packet).unwrap_or(fallback);
            self.cancel_packet(packet, reason);
        }
    }

    fn cancel_packet(&mut self, packet: FramePacket, reason: CancelReason) {
        let mut returns = RenderReturns::default();
        GpuRenderer::cancel_packet(packet, reason, &mut returns);
        self.finish_returns(returns);
    }

    fn consume_packet(&mut self, packet: FramePacket) {
        if let Some(reason) = self.validate(&packet) {
            self.cancel_packet(packet, reason);
            return;
        }
        // A packet `validate` let through has a surface or a test target.
        let (width, height) = packet.viewport;
        #[cfg(feature = "test-support")]
        if self.surface.is_none()
            && let Some(test) = self.test_target.as_mut()
            && test.swapchain().is_none()
        {
            let texture = test.fresh_texture(&self.device, self.gpu_renderer.surface_format());
            self.render_offscreen(packet, (width, height), &texture);
            return;
        }
        self.render_to_image(packet, width, height);
    }

    fn render_to_image(&mut self, packet: FramePacket, width: u32, height: u32) {
        // A lost device takes no image and configures no surface.
        if self.gpu_renderer.device_errors.lost() {
            self.cancel_packet(packet, CancelReason::DeviceLost);
            return;
        }
        let displaced = match self
            .gpu_renderer
            .shows(&mut self.submit, &packet, (width, height))
        {
            crate::render::ShowsResult::Shown(displaced) => {
                self.finish_returns(RenderReturns {
                    scene: Some(packet.scenes),
                    frame_id: packet.frame_id,
                    outcome: PresentOutcome::Unchanged,
                    recycled_damage: displaced,
                    recycled_culled: packet.culled.and_then(crate::frame::SharedRects::into_arc),
                    ..RenderReturns::default()
                });
                return;
            }
            crate::render::ShowsResult::Changed(displaced) => displaced,
        };
        let Some(image) = self.undrawn.take().or_else(|| self.acquire_image()) else {
            let mut returns = RenderReturns {
                recycled_damage: displaced,
                ..RenderReturns::default()
            };
            GpuRenderer::cancel_packet(packet, CancelReason::SurfaceUnavailable, &mut returns);
            self.finish_returns(returns);
            return;
        };
        let after_acquire_ns = self.now();
        if let Some(delay) = cranpose_core::DIAGNOSTICS.encode_delay_ms.parse::<u64>() {
            std::thread::sleep(Duration::from_millis(delay));
        }
        #[cfg(feature = "test-support")]
        self.hold_at(crate::present_thread::HoldPoint::AfterAcquire);
        let (texture, content) = match &image {
            PresentImage::Surface(frame) => (&frame.texture, crate::frame::ImageContent::of(frame)),
            #[cfg(feature = "test-support")]
            PresentImage::Test(index) => self
                .test_target
                .as_ref()
                .expect("a test image needs its target")
                .image(*index),
        };
        let view = texture.create_view(&wgpu::TextureViewDescriptor {
            format: Some(self.gpu_renderer.surface_format().remove_srgb_suffix()),
            ..Default::default()
        });
        let mut returns = RenderReturns {
            recycled_damage: displaced,
            ..RenderReturns::default()
        };
        let result = self.gpu_renderer.render(
            &mut self.submit,
            (width, height),
            packet,
            self.surface_epoch,
            &mut returns,
            FrameOutput::display(texture, &view, content),
        );
        let after_render_ns = self.now();
        if matches!(returns.outcome, PresentOutcome::Cancelled(_)) {
            self.undrawn = Some(image);
        } else if self.status.enter_window(self.surface_epoch) {
            #[cfg(feature = "test-support")]
            self.hold_at(crate::present_thread::HoldPoint::InPresent);
            self.present_image(image);
            self.status.leave_window();
        } else {
            // The window went while the frame drew: a present now would
            // reach a window the platform took back.
            returns.outcome = PresentOutcome::Cancelled(CancelReason::SurfaceUnavailable);
        }
        returns.timings = PresentTimings {
            after_acquire_ns,
            after_render_ns,
            after_present_ns: self.now(),
        };
        if let Err(error) = result {
            log::error!("[present-runtime] render error: {error}");
            self.status
                .last_error_frame
                .store(returns.frame_id.max(1), Ordering::Relaxed);
        }
        self.finish_returns(returns);
    }

    fn present_placeholder_frame(&mut self) {
        if self.surface.is_none() {
            #[cfg(feature = "test-support")]
            if let Some(test) = &self.test_target {
                let texture = test.fresh_texture(&self.device, self.gpu_renderer.surface_format());
                let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
                crate::initial_present::clear_to_default_background(
                    &self.device,
                    &self.gpu_renderer.queue,
                    &view,
                );
                self.status
                    .placeholder_frames
                    .fetch_add(1, Ordering::Relaxed);
            }
            return;
        }
        if let Some(frame) = self.acquire_with_one_retry() {
            let view = frame.texture.create_view(&wgpu::TextureViewDescriptor {
                format: Some(self.gpu_renderer.surface_format().remove_srgb_suffix()),
                ..Default::default()
            });
            crate::initial_present::clear_to_default_background(
                &self.device,
                &self.gpu_renderer.queue,
                &view,
            );
            if self.status.enter_window(self.surface_epoch) {
                self.gpu_renderer.queue.present(frame);
                self.status.leave_window();
                self.status
                    .placeholder_frames
                    .fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    // The next image of the test swapchain, or else of the surface.
    fn acquire_image(&mut self) -> Option<PresentImage> {
        #[cfg(feature = "test-support")]
        if let Some(swapchain) = self.test_target.as_mut().and_then(TestTarget::swapchain) {
            return Some(PresentImage::Test(swapchain.acquire()));
        }
        self.acquire_with_one_retry().map(PresentImage::Surface)
    }

    fn present_image(&mut self, image: PresentImage) {
        match image {
            PresentImage::Surface(frame) => self.present(frame),
            #[cfg(feature = "test-support")]
            PresentImage::Test(index) => {
                if let Some(swapchain) = self.test_target.as_mut().and_then(TestTarget::swapchain) {
                    swapchain.present(index);
                    frame_history::count_present();
                }
            }
        }
    }

    fn acquire_with_one_retry(&mut self) -> Option<wgpu::SurfaceTexture> {
        if self.surface_terminated() {
            return None;
        }
        let surface = self.surface.as_ref()?;
        match Self::acquire(surface) {
            AcquireOutcome::Ready(frame) => Some(frame),
            AcquireOutcome::Skip => None,
            AcquireOutcome::Reconfigure => {
                let config = self.config.clone()?;
                self.reconfigure(&config);
                let surface = self.surface.as_ref()?;
                match Self::acquire(surface) {
                    AcquireOutcome::Ready(frame) => Some(frame),
                    _ => None,
                }
            }
        }
    }

    fn acquire(surface: &wgpu::Surface<'static>) -> AcquireOutcome {
        match surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(frame) => AcquireOutcome::Ready(frame),
            wgpu::CurrentSurfaceTexture::Suboptimal(frame) => {
                log::debug!("[present-runtime] surface suboptimal, rendering current frame");
                AcquireOutcome::Ready(frame)
            }
            wgpu::CurrentSurfaceTexture::Lost | wgpu::CurrentSurfaceTexture::Outdated => {
                AcquireOutcome::Reconfigure
            }
            wgpu::CurrentSurfaceTexture::Timeout => {
                log::debug!("[present-runtime] surface timeout, skipping frame");
                AcquireOutcome::Skip
            }
            wgpu::CurrentSurfaceTexture::Occluded => {
                log::debug!("[present-runtime] surface occluded, skipping frame");
                AcquireOutcome::Skip
            }
            wgpu::CurrentSurfaceTexture::Validation => {
                log::error!("[present-runtime] surface validation error, skipping frame");
                AcquireOutcome::Skip
            }
        }
    }

    #[cfg(feature = "test-support")]
    fn render_offscreen(
        &mut self,
        packet: FramePacket,
        (width, height): (u32, u32),
        texture: &wgpu::Texture,
    ) {
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let after_acquire_ns = self.now();
        let mut returns = RenderReturns::default();
        let result = self.gpu_renderer.render(
            &mut self.submit,
            (width, height),
            packet,
            self.surface_epoch,
            &mut returns,
            FrameOutput::display(texture, &view, crate::frame::ImageContent::Untracked),
        );
        let after_render_ns = self.now();
        returns.timings = PresentTimings {
            after_acquire_ns,
            after_render_ns,
            after_present_ns: self.now(),
        };
        if let Err(error) = result {
            log::error!("[present-runtime] offscreen render error: {error}");
            self.status
                .last_error_frame
                .store(returns.frame_id.max(1), Ordering::Relaxed);
        }
        self.finish_returns(returns);
    }

    // Draws a warm frame and hands it back as any other.
    fn draw_warm_frame(&mut self, warm: WarmFrame) {
        let after_acquire_ns = self.now();
        let mut returns = RenderReturns::default();
        let result = crate::next_backend::draw_warm_frame(
            (&mut self.gpu_renderer, &mut self.submit),
            &mut self.warm_image,
            warm,
            &mut returns,
        );
        let after_render_ns = self.now();
        returns.timings = PresentTimings {
            after_acquire_ns,
            after_render_ns,
            after_present_ns: after_render_ns,
        };
        if let Err(error) = result {
            log::error!("[present-runtime] warm frame: {error}");
        }
        self.finish_returns(returns);
    }

    fn finish_returns(&mut self, returns: RenderReturns) {
        self.gpu_renderer.advance_painting(Some(returns.outcome));
        *self
            .status
            .last_frame_stats
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = self.gpu_renderer.last_frame_stats();
        self.status
            .needs_frame_warmup
            .store(self.gpu_renderer.needs_frame_warmup(), Ordering::Relaxed);
        *self
            .status
            .fill_due
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = self.gpu_renderer.layer_cache.fills.due();
        self.status.drew_placeholder.store(
            self.gpu_renderer.pipelines.drew_placeholder.get(),
            Ordering::Relaxed,
        );
        self.status.paints.store(
            self.gpu_renderer.layer_cache.paintings.at_work(),
            Ordering::Relaxed,
        );
        if returns.outcome == PresentOutcome::Presented {
            self.status.presented_frames.fetch_add(1, Ordering::Relaxed);
        }
        self.status.last_present_outcome.store(
            encode_present_outcome(returns.outcome, returns.frame_id),
            Ordering::Relaxed,
        );
        self.status.render_damage_allocations.store(
            self.gpu_renderer.damage.pool.allocations(),
            Ordering::Relaxed,
        );
        match self.returns_tx.try_send(returns) {
            Ok(()) => {
                self.status.returned_frames.fetch_add(1, Ordering::Release);
            }
            Err(TrySendError::Full(_)) => {
                log::error!("[present-runtime] returns channel full; depth-one credit violated");
            }
            Err(TrySendError::Disconnected(_)) => {}
        }
        (self.waker)();
    }

    /// Gives the current surface a new configuration, letting the platform's
    /// observer act on the swapchain it replaces first.
    fn reconfigure(&mut self, config: &wgpu::SurfaceConfiguration) {
        let Some(surface) = self.surface.as_ref() else {
            return;
        };
        if !self.status.enter_window(self.surface_epoch) {
            return;
        }
        if let Some(observer) = self.observer.as_mut() {
            observer.before_reconfigure(surface);
        }
        surface.configure(&self.device, config);
        self.status.leave_window();
    }

    // Holds the thread at `point` when a test asked for it there.
    #[cfg(feature = "test-support")]
    fn hold_at(&mut self, point: crate::present_thread::HoldPoint) {
        if let Some((_, held, release)) = self.frame_hold.take_if(|(at, ..)| *at == point) {
            answer(&held, ());
            // The test sends nothing: this waits until it drops its end.
            while release.recv().is_ok() {}
        }
    }

    /// Presents `frame` on the current surface, with the platform's
    /// observer on either side of it.
    fn present(&mut self, frame: wgpu::SurfaceTexture) {
        let observed = self.observer.as_mut().zip(self.surface.as_ref());
        if let Some((observer, surface)) = observed {
            observer.before_present(surface);
            frame_history::present(&self.gpu_renderer.queue, frame);
            observer.after_present(surface);
        } else {
            frame_history::present(&self.gpu_renderer.queue, frame);
        }
    }

    // Whether the platform took back the window of the thread's surface.
    fn surface_terminated(&self) -> bool {
        self.status.is_terminated(self.surface_epoch)
    }

    fn now(&self) -> i64 {
        self.clock.as_ref().map_or(0, |clock| clock())
    }
}

enum AcquireOutcome {
    Ready(wgpu::SurfaceTexture),
    Reconfigure,
    Skip,
}

const _: () = {
    const fn assert_send<T: Send>() {}
    assert_send::<PresentRuntimeInit>();
    assert_send::<PresentControl>();
    assert_send::<PresentMsg>();
    assert_send::<PresentWaker>();
    assert_send::<Option<PresentClock>>();
    assert_send::<Arc<PresentStatus>>();
    assert_send::<SyncSender<RenderReturns>>();
};
