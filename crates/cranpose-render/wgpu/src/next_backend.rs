//! A backend made ready beside the one that draws the window, to take its
//! frames over between two of them. A renderer that takes a window cold
//! spends its first frame building pipelines, atlases and buffers, and the
//! window shows that frame late. The prepared backend draws warm frames of
//! the current scene into an image of its own first, while the window keeps
//! its frames, and takes the surface once its frames draw as fast as the
//! warm renderer's.

use std::sync::{
    Arc,
    mpsc::{Receiver, TryRecvError, sync_channel},
};

use crate::{
    GpuTarget, PresentObserver, WgpuRenderer, WgpuRendererError,
    frame::ImageContent,
    frame_packet::{FramePacket, PresentOutcome, RenderReturns},
    frontend::PacketFor,
    pipeline_compiler::PipelineCompilation,
    present_backend::{PresentBackend, SyncPresenter, SyncPresenterBox},
    present_handle::PresentHandle,
    present_runtime::{PresentControl, WarmFrame},
    render::{FrameOutput, FrameSubmit, GpuRenderer},
};

/// How far the backend a [`WgpuRenderer`] prepares to take its frames over
/// has come.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NextBackend {
    /// No backend is prepared.
    None,
    /// The prepared backend still draws its warm frames.
    Warming,
    /// The prepared backend draws a frame as fast as the backend that draws
    /// the window: it may take the window between two frames.
    Ready,
}

/// What [`WgpuRenderer::adopt_inline`] did.
pub enum InlineAdoption {
    /// Nothing yet: frames are still on the present thread, or it has not
    /// handed the surface back. The caller asks again as the thread wakes
    /// it.
    Waiting,
    /// The inline renderer draws the frames, into the surface the thread
    /// handed back, configured as it was.
    Adopted(wgpu::Surface<'static>),
    /// The inline renderer draws the frames; the thread held no surface, so
    /// the caller makes one.
    Surfaceless,
}

pub(crate) enum Next {
    None,
    Thread {
        handle: PresentHandle,
        epoch: u64,
        warmth: Warmth,
    },
    Inline {
        presenter: SyncPresenterBox,
        epoch: u64,
        warmth: Warmth,
        image: Option<wgpu::Texture>,
        // The present thread's answer to the request for its surface.
        handed_back: Option<Receiver<Option<wgpu::Surface<'static>>>>,
    },
}

// The warm frames a prepared backend drew.
#[derive(Default)]
pub(crate) struct Warmth {
    frames: u32,
    ready: bool,
}

// A backend takes the window once a warm frame drew with no stand-in and
// left nothing to finish, the second warm frame at the earliest: the first
// one makes the renderer's buffers. Frames that keep missing a cache, as an
// animation's may, hold it back no longer than this many frames.
const MIN_WARM_FRAMES: u32 = 2;
const MAX_WARM_FRAMES: u32 = 6;

impl Warmth {
    fn note(&mut self, outcome: PresentOutcome, settled: bool) {
        if outcome != PresentOutcome::Presented {
            return;
        }
        self.frames += 1;
        self.ready = self.frames >= MAX_WARM_FRAMES || (self.frames >= MIN_WARM_FRAMES && settled);
    }

    fn state(&self) -> NextBackend {
        if self.ready {
            NextBackend::Ready
        } else {
            NextBackend::Warming
        }
    }
}

// The image warm frames draw into, made as `config` makes a surface's
// images: kept while the configuration stays.
pub(crate) fn warm_image<'a>(
    device: &wgpu::Device,
    config: &wgpu::SurfaceConfiguration,
    image: &'a mut Option<wgpu::Texture>,
) -> &'a wgpu::Texture {
    let fits = image.as_ref().is_some_and(|image| {
        (image.width(), image.height(), image.format(), image.usage())
            == (config.width, config.height, config.format, config.usage)
    });
    if !fits {
        *image = None;
    }
    image.get_or_insert_with(|| {
        device.create_texture(&wgpu::TextureDescriptor {
            view_formats: &config.view_formats,
            ..crate::texture_2d_descriptor(
                Some("Warm Frame Image"),
                (config.width, config.height),
                config.format,
                config.usage,
            )
        })
    })
}

// Draws `packet` with `renderer` into `image`, made as `config` makes the
// surface's images, as the window's first frame would draw it.
pub(crate) fn draw_warm_frame(
    (renderer, submit): (&mut GpuRenderer, &mut FrameSubmit),
    image: &mut Option<wgpu::Texture>,
    WarmFrame { packet, config }: WarmFrame,
    returns: &mut RenderReturns,
) -> Result<(), String> {
    let texture = warm_image(&renderer.device, &config, image);
    let view = texture.create_view(&wgpu::TextureViewDescriptor {
        format: Some(renderer.surface_format().remove_srgb_suffix()),
        ..Default::default()
    });
    let surface_epoch = packet.surface_epoch;
    renderer.render(
        submit,
        packet.viewport,
        packet,
        surface_epoch,
        returns,
        FrameOutput::display(texture, &view, ImageContent::Untracked),
    )
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "the renderer's next backend in its own file"
)]
impl WgpuRenderer {
    /// Starts a present thread on `target` beside the backend that draws
    /// now, which keeps drawing the frames until
    /// [`adopt_present_thread`](Self::adopt_present_thread). `waker`, `clock`
    /// and `observer` are those of
    /// [`init_gpu_threaded`](Self::init_gpu_threaded). Frames warm the thread
    /// through [`warm_next_backend`](Self::warm_next_backend).
    pub fn prepare_present_thread(
        &mut self,
        target: GpuTarget,
        waker: Arc<dyn Fn() + Send + Sync>,
        clock: Option<Arc<dyn Fn() -> i64 + Send + Sync>>,
        observer: Option<Box<dyn PresentObserver>>,
    ) -> Result<(), WgpuRendererError> {
        let epoch = self.renderer_epoch.wrapping_add(1);
        let shared_images = match &self.backend {
            PresentBackend::Sync(sync) if Arc::ptr_eq(&sync.renderer.device, &target.device) => {
                sync.renderer.shared_images()
            }
            _ => None,
        };
        let handle = self.spawn_present_thread(
            move || Some((target, observer)),
            epoch,
            shared_images,
            crate::gpu_target::StartupWorkers::Defer,
            (waker, clock),
        )?;
        self.next = Next::Thread {
            handle,
            epoch,
            warmth: Warmth::default(),
        };
        Ok(())
    }

    /// Builds a renderer that draws on the calling thread on `target`,
    /// beside the present thread that draws the frames now, which keeps
    /// drawing them until [`adopt_inline`](Self::adopt_inline). Frames warm
    /// the renderer through [`warm_next_backend`](Self::warm_next_backend).
    pub fn prepare_inline(&mut self, target: GpuTarget) {
        let epoch = self.renderer_epoch.wrapping_add(1);
        let init = self.gpu_init(target, epoch, PipelineCompilation::Background);
        self.next = Next::Inline {
            presenter: self.sync_presenter(init),
            epoch,
            warmth: Warmth::default(),
            image: None,
            handed_back: None,
        };
    }

    /// Has the prepared backend draw the current scene into an image of its
    /// own, made as `config` makes the window surface's images, unless a
    /// warm frame of it is still on the present thread, and says how far
    /// the backend has come.
    pub fn warm_next_backend(&mut self, config: &wgpu::SurfaceConfiguration) -> NextBackend {
        let root_scale = self.frontend.root_scale;
        let surface_epoch = self.surface_epoch;
        match &mut self.next {
            Next::None => NextBackend::None,
            Next::Thread {
                handle,
                epoch,
                warmth,
            } => {
                while let Some(returns) = handle.try_drain() {
                    let status = handle.status();
                    let settled = !status
                        .drew_placeholder
                        .load(std::sync::atomic::Ordering::Relaxed)
                        && !status.warmup_due();
                    warmth.note(returns.outcome, settled);
                    self.frontend.apply_warm_returns(returns);
                }
                if handle.status().has_pending_background_work() {
                    handle.status().start_pending_background_work();
                }
                if warmth.ready || !handle.is_idle() {
                    return warmth.state();
                }
                let Some(packet) = warm_packet(
                    &mut self.frontend,
                    config,
                    (*epoch, surface_epoch),
                    root_scale,
                ) else {
                    return warmth.state();
                };
                if let Err(frame) = handle.warm(WarmFrame {
                    packet,
                    config: config.clone(),
                }) {
                    let mut returns = RenderReturns::default();
                    GpuRenderer::cancel_packet(
                        frame.packet,
                        crate::CancelReason::SurfaceUnavailable,
                        &mut returns,
                    );
                    self.frontend.apply_warm_returns(returns);
                }
                warmth.state()
            }
            Next::Inline {
                presenter,
                epoch,
                warmth,
                image,
                ..
            } => {
                if warmth.ready {
                    return NextBackend::Ready;
                }
                let Some(packet) = warm_packet(
                    &mut self.frontend,
                    config,
                    (*epoch, surface_epoch),
                    root_scale,
                ) else {
                    return warmth.state();
                };
                let mut returns = RenderReturns::default();
                let SyncPresenter { renderer, submit } = &mut **presenter;
                let warm = WarmFrame {
                    packet,
                    config: config.clone(),
                };
                if let Err(error) = draw_warm_frame((renderer, submit), image, warm, &mut returns) {
                    log::error!("[next-backend] warm frame: {error}");
                }
                if returns.needs_background_start {
                    renderer.start_pending_background_work();
                }
                let settled =
                    !renderer.pipelines.drew_placeholder.get() && !renderer.needs_frame_warmup();
                warmth.note(returns.outcome, settled);
                self.frontend.apply_warm_returns(returns);
                warmth.state()
            }
        }
    }

    /// Hands the prepared present thread `surface`, configured as `config`,
    /// which the calling thread presented the window's frames to: it keeps
    /// showing the last of them until the thread presents the next
    /// published frame into it. The backend that drew so far goes. Gives
    /// `surface` back, with nothing changed, unless a present thread is
    /// prepared and has no warm frame left to hand back.
    pub fn adopt_present_thread(
        &mut self,
        surface: wgpu::Surface<'static>,
        config: wgpu::SurfaceConfiguration,
    ) -> Result<(), wgpu::Surface<'static>> {
        let idle = matches!(&self.next, Next::Thread { handle, .. } if handle.is_idle());
        if !idle {
            return Err(surface);
        }
        let Next::Thread { handle, epoch, .. } = std::mem::replace(&mut self.next, Next::None)
        else {
            return Err(surface);
        };
        let surface_epoch = self.take_over(PresentBackend::Threaded(handle), epoch);
        forget_pictures(&surface);
        if let PresentBackend::Threaded(handle) = &self.backend {
            handle.send_control(PresentControl::AdoptSurface {
                surface,
                config,
                surface_epoch,
            });
        }
        Ok(())
    }

    /// Moves the frames to the prepared inline renderer once the present
    /// thread hands back the window's surface, configured as it was. The
    /// thread is asked for it once every frame published to it came back;
    /// until it answers, the caller publishes no frame and asks again as the
    /// thread wakes it. The present thread goes without a wait.
    pub fn adopt_inline(&mut self) -> InlineAdoption {
        let Next::Inline { handed_back, .. } = &mut self.next else {
            return InlineAdoption::Waiting;
        };
        let PresentBackend::Threaded(handle) = &self.backend else {
            return InlineAdoption::Waiting;
        };
        let Some(answer) = handed_back else {
            if handle.is_idle() {
                let (reply, answer) = sync_channel(1);
                handle.send_control(PresentControl::ReturnSurface { reply });
                *handed_back = Some(answer);
            }
            return InlineAdoption::Waiting;
        };
        let returned = match answer.try_recv() {
            Ok(returned) => returned,
            Err(TryRecvError::Empty) => return InlineAdoption::Waiting,
            Err(TryRecvError::Disconnected) => None,
        };
        let Next::Inline {
            presenter, epoch, ..
        } = std::mem::replace(&mut self.next, Next::None)
        else {
            return InlineAdoption::Waiting;
        };
        self.take_over(PresentBackend::Sync(presenter), epoch);
        returned.map_or(InlineAdoption::Surfaceless, |surface| {
            forget_pictures(&surface);
            InlineAdoption::Adopted(surface)
        })
    }

    /// Drops the backend prepared to take the frames over, without waiting
    /// for the pipelines it builds.
    pub fn cancel_next_backend(&mut self) {
        match std::mem::replace(&mut self.next, Next::None) {
            Next::None => {}
            Next::Thread { handle, .. } => self.retire(PresentBackend::Threaded(handle)),
            Next::Inline { presenter, .. } => self.retire(PresentBackend::Sync(presenter)),
        }
    }

    // Makes `backend`, built for `epoch`, the one that draws the frames, on
    // a surface epoch of its own, which it returns; the backend that drew
    // them so far goes without a wait.
    fn take_over(&mut self, backend: PresentBackend, epoch: u64) -> u64 {
        let retired = std::mem::replace(&mut self.backend, backend);
        self.renderer_epoch = epoch;
        self.frontend
            .reset_retained(PipelineCompilation::Background);
        self.note_surface_reconfigured();
        self.retire(retired);
        self.surface_epoch
    }

    // Lets `backend` go without waiting for it: a present thread stops on
    // its own time, and the builds in flight of an inline renderer's
    // compiler end on a thread of their own. Each thread is joined when it
    // ended or the renderer goes.
    pub(crate) fn retire(&mut self, backend: PresentBackend) {
        self.retired.retain(|thread| !thread.is_finished());
        let thread = match backend {
            PresentBackend::None => None,
            PresentBackend::Sync(presenter) => retire_inline(presenter),
            PresentBackend::Threaded(handle) => handle.retire(),
        };
        self.retired.extend(thread);
    }

    // Hands the retired threads to a thread of their own that waits for
    // them, so the caller waits for no frame they draw.
    pub(crate) fn wait_for_retired_elsewhere(&mut self) {
        let retired = std::mem::take(&mut self.retired);
        if retired.is_empty() {
            return;
        }
        let waiter = crate::pipeline_compiler::spawn_named_thread_with_stack(
            "cranpose-present-retire",
            None,
            move || join_retired(retired),
        );
        if let Err(error) = waiter {
            log::warn!("[next-backend] retired thread waiter: {error}");
        }
    }
}

// Waits for each retired thread to end.
pub(crate) fn join_retired(retired: impl IntoIterator<Item = std::thread::JoinHandle<()>>) {
    for thread in retired {
        if thread.join().is_err() {
            log::error!("[present-runtime] a retired present thread panicked");
        }
    }
}

// The renderer that takes `surface` over follows none of the pictures that
// its images hold, so it draws each of them whole. A surface that forgets
// them copies the first picture of that renderer into the other images.
fn forget_pictures(surface: &wgpu::Surface<'_>) {
    surface.forget_presented_images();
}

// Drops `presenter` and hands the last share of its compiler's workers to a
// thread, where the drop waits for the builds in flight.
fn retire_inline(presenter: SyncPresenterBox) -> Option<std::thread::JoinHandle<()>> {
    let workers = presenter.renderer.effect_renderer.compiler().workers();
    drop(presenter);
    let workers = workers?;
    crate::pipeline_compiler::spawn_named_thread_with_stack(
        "cranpose-compiler-retire",
        None,
        move || drop(workers),
    )
    .map_err(|error| log::warn!("[next-backend] compiler retire thread: {error}"))
    .ok()
}

// A packet of the current scene for a warm frame of the backend built for
// `epoch`, at the size of the images `config` makes.
fn warm_packet(
    frontend: &mut crate::frontend::RendererFrontend,
    config: &wgpu::SurfaceConfiguration,
    (renderer_epoch, surface_epoch): (u64, u64),
    root_scale: f32,
) -> Option<FramePacket> {
    frontend.build_frame_packet_with_scale(
        (config.width, config.height, root_scale),
        renderer_epoch,
        surface_epoch,
        PacketFor::Capture,
    )
}
