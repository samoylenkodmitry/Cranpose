//! Who presents the primary window's frames. Inline, the loop takes the
//! surface's image, draws the frame into it and presents it. On the
//! renderer's present thread, the thread owns the surface: the loop
//! publishes a frame and composes the next one while the thread draws.
//! A move between the two prepares the other backend and warms it on the
//! current scene while the frames stay where they are, then hands the
//! surface over between two frames.

use std::{
    collections::VecDeque,
    sync::{Arc, OnceLock},
    time::{Duration, Instant},
};

use cranpose_render_wgpu::{
    GpuTarget, InlineAdoption, NextBackend, PresentOutcome, PresentTimings, PublishOutcome,
    WgpuRenderer,
};

use super::{
    SurfaceFrame, current_surface_texture,
    frame_telemetry::log_thread_frame_telemetry,
    present_choice::{PresentChoice, PresentMode},
};

pub(super) struct PrimaryPresent {
    target: Target,
    choice: PresentChoice,
    // The mode the frames asked for since the window last looked.
    wanted: Option<PresentMode>,
    // The mode a backend is prepared for, and how far it has come.
    moving: Option<(PresentMode, NextBackend)>,
    // Whether the window's surface took a configuration the present thread
    // may have missed as it handed the surface back.
    reconfigure_on_return: bool,
    // Whether the frames leave a present thread on a lost device for an
    // inline renderer on its successor, which takes the surface unwarmed.
    recovering: bool,
    // The physical extent the surface was last configured for, or `None`
    // while collapsed to zero or awaiting reconfiguration after recovery.
    configured_extent: Option<(u32, u32)>,
}

enum Target {
    Inline(wgpu::Surface<'static>),
    Thread(PublishedFrames),
}

// The frames on the present thread, oldest first: when each started and
// when its update ended and its packet left the loop, and what the thread
// made of it once it came back.
pub(super) struct PublishedFrames(VecDeque<PublishedFrame>);

pub(super) struct PublishedFrame {
    id: u64,
    pub(super) started_at: Instant,
    input_at: Option<Instant>,
    after_update: Instant,
    published_at: Instant,
    returned: Option<(PresentOutcome, PresentTimings)>,
}

// What a move of the window's frames needs: the window's GPU, its
// surface's configuration and the loop the present thread wakes.
pub(super) struct PresentHost<'a> {
    pub(super) gpu: &'a crate::GpuContext,
    pub(super) config: &'a wgpu::SurfaceConfiguration,
    pub(super) proxy: &'a winit::event_loop::EventLoopProxy,
}

impl PresentHost<'_> {
    fn waker(&self) -> Arc<dyn Fn() + Send + Sync> {
        let proxy = self.proxy.clone();
        Arc::new(move || proxy.wake_up())
    }

    fn target(&self) -> GpuTarget {
        GpuTarget::on_adapter(
            &self.gpu.adapter,
            Arc::clone(&self.gpu.device),
            Arc::clone(&self.gpu.queue),
            crate::surface_format::display_surface_view_format(self.config.format),
        )
    }
}

impl PrimaryPresent {
    // Presents `surface`, configured as `host.config`, where `choice` starts.
    pub(super) fn new(
        renderer: &mut WgpuRenderer,
        surface: wgpu::Surface<'static>,
        choice: PresentChoice,
        host: &PresentHost<'_>,
    ) -> Self {
        let target = match choice.start() {
            PresentMode::Inline => Target::Inline(surface),
            PresentMode::Thread => on_thread(renderer, surface, host),
        };
        Self {
            target,
            choice,
            wanted: None,
            moving: None,
            reconfigure_on_return: false,
            recovering: false,
            configured_extent: Some((host.config.width, host.config.height)),
        }
    }

    pub(super) fn configured_extent(&self) -> Option<(u32, u32)> {
        self.configured_extent
    }

    pub(super) fn mark_collapsed(&mut self) {
        self.configured_extent = None;
    }

    fn mode(&self) -> PresentMode {
        match self.target {
            Target::Inline(_) => PresentMode::Inline,
            Target::Thread(_) => PresentMode::Thread,
        }
    }

    // The mode the frames go to: the one a backend is prepared for, else
    // the one they are in.
    fn heading(&self) -> PresentMode {
        self.moving.map_or_else(|| self.mode(), |(next, _)| next)
    }

    // Takes the next step of a move the frames asked for: prepares the
    // other backend, drops it when the work no longer asks for it, has it
    // draw a warm frame, or hands it the surface once it is warm. True when
    // the window's frames moved. A surface made anew is made for `window`.
    pub(super) fn step(
        &mut self,
        renderer: &mut WgpuRenderer,
        host: &PresentHost<'_>,
        window: &Arc<dyn winit::window::Window>,
    ) -> bool {
        match (self.wanted.take(), self.moving) {
            (Some(wanted), None) if wanted != self.mode() => self.prepare(wanted, renderer, host),
            (Some(wanted), Some((next, _))) if wanted != next && !self.recovering => {
                log::info!("[present-thread] the work no longer asks for {next:?}");
                renderer.cancel_next_backend();
                self.moving = None;
                self.choice.restart(Instant::now());
            }
            _ => {}
        }
        let Some((next, _)) = self.moving else {
            return false;
        };
        let state = if self.recovering {
            NextBackend::Ready
        } else {
            let started_at = Instant::now();
            let state = renderer.warm_next_backend(host.config);
            if state != NextBackend::Ready || self.moving != Some((next, NextBackend::Ready)) {
                log::info!(
                    "[present-thread] {next:?} {state:?} ({:.2} ms on the loop)",
                    started_at.elapsed().as_secs_f64() * 1000.0
                );
            }
            state
        };
        self.moving = (state != NextBackend::None).then_some((next, state));
        if state != NextBackend::Ready {
            return false;
        }
        let started_at = Instant::now();
        let moved = match next {
            PresentMode::Thread => self.adopt_thread(renderer, host.config),
            PresentMode::Inline => self.adopt_inline(renderer, host, window),
        };
        if moved {
            self.choice.restart(Instant::now());
            self.moving = None;
            self.recovering = false;
            self.wanted = self.choice.pinned().filter(|pinned| *pinned != next);
            log::info!(
                "[present-thread] primary window presents {next:?} (hand-over {:.2} ms)",
                started_at.elapsed().as_secs_f64() * 1000.0
            );
        }
        moved
    }

    fn prepare(&mut self, mode: PresentMode, renderer: &mut WgpuRenderer, host: &PresentHost<'_>) {
        let started_at = Instant::now();
        let prepared = match mode {
            PresentMode::Thread => renderer
                .prepare_present_thread(host.target(), host.waker(), Some(clock()), None)
                .map_err(|error| log::error!("present thread unavailable: {error:?}"))
                .is_ok(),
            PresentMode::Inline => {
                renderer.prepare_inline(host.target());
                true
            }
        };
        if prepared {
            self.moving = Some((mode, NextBackend::Warming));
        }
        log::info!(
            "[present-thread] prepare {mode:?} ({:.2} ms)",
            started_at.elapsed().as_secs_f64() * 1000.0
        );
    }

    fn adopt_thread(
        &mut self,
        renderer: &mut WgpuRenderer,
        config: &wgpu::SurfaceConfiguration,
    ) -> bool {
        let frames = Target::Thread(PublishedFrames(VecDeque::with_capacity(2)));
        let Target::Inline(surface) = std::mem::replace(&mut self.target, frames) else {
            return false;
        };
        match renderer.adopt_present_thread(surface, config.clone()) {
            Ok(()) => true,
            Err(surface) => {
                self.target = Target::Inline(surface);
                false
            }
        }
    }

    fn adopt_inline(
        &mut self,
        renderer: &mut WgpuRenderer,
        host: &PresentHost<'_>,
        window: &Arc<dyn winit::window::Window>,
    ) -> bool {
        let surface = match renderer.adopt_inline() {
            InlineAdoption::Waiting => return false,
            InlineAdoption::Adopted(surface) => surface,
            InlineAdoption::Surfaceless => {
                log::warn!("[present-thread] the present thread held no surface: made anew");
                match host.gpu.instance.create_surface(Arc::clone(window)) {
                    Ok(surface) => {
                        self.reconfigure_on_return = true;
                        surface
                    }
                    Err(error) => {
                        log::error!("primary window: no surface: {error}");
                        return false;
                    }
                }
            }
        };
        if std::mem::take(&mut self.reconfigure_on_return) {
            surface.configure(&host.gpu.device, host.config);
            self.configured_extent = Some((host.config.width, host.config.height));
        }
        self.target = Target::Inline(surface);
        true
    }

    // Moves the frames to `target`, a device that replaces a lost one, and
    // drops a backend prepared to take them. A window presenting inline
    // gets its surface back at once: the caller configures it and gives the
    // renderer the device. The present thread keeps the surface until it
    // hands it to an inline renderer prepared on the device, at a later
    // step; nothing waits for it. The frames then move to a thread the
    // setting pins once a thread is warm there.
    pub(super) fn recover(
        &mut self,
        renderer: &mut WgpuRenderer,
        target: GpuTarget,
    ) -> Option<&wgpu::Surface<'static>> {
        renderer.cancel_next_backend();
        self.moving = None;
        self.wanted = None;
        self.configured_extent = None;
        match &self.target {
            Target::Inline(surface) => Some(surface),
            Target::Thread(_) => {
                renderer.prepare_inline(target);
                self.moving = Some((PresentMode::Inline, NextBackend::Ready));
                self.recovering = true;
                self.reconfigure_on_return = true;
                None
            }
        }
    }

    // Notes the work of a frame that reached the window, as the loop would
    // do it inline, on a display that shows a frame each `interval`.
    pub(super) fn note_frame(&mut self, work: Duration, interval: Duration) {
        let heading = self.heading();
        self.wanted = self
            .choice
            .note((work, Instant::now()), interval, heading)
            .or(self.wanted);
    }

    pub(super) fn frames(&mut self) -> Option<&mut PublishedFrames> {
        match &mut self.target {
            Target::Inline(_) => None,
            Target::Thread(frames) => Some(frames),
        }
    }

    // Folds back the frames the thread returned.
    pub(super) fn drain(&mut self, renderer: &mut WgpuRenderer) {
        if let Target::Thread(frames) = &mut self.target {
            frames.drain(renderer);
        }
    }

    // The oldest frame the thread returned, which the loop has not taken.
    pub(super) fn take_returned(&mut self) -> Option<PublishedFrame> {
        match &mut self.target {
            Target::Inline(_) => None,
            Target::Thread(frames) => frames.take_returned(),
        }
    }

    // Whether the window takes a frame now: inline always, on the thread
    // once the thread has room for one and keeps the surface.
    pub(super) fn has_credit(&mut self, renderer: &mut WgpuRenderer) -> bool {
        self.drain(renderer);
        self.moving != Some((PresentMode::Inline, NextBackend::Ready))
            && renderer.has_frame_credit()
    }

    // The surface's next image when the loop presents; none when the thread
    // owns the surface.
    pub(super) fn current_texture(&self) -> SurfaceFrame {
        match &self.target {
            Target::Inline(surface) => current_surface_texture(surface, "primary window"),
            Target::Thread(_) => SurfaceFrame::Skip,
        }
    }

    pub(super) fn inline(&self) -> Option<&wgpu::Surface<'static>> {
        match &self.target {
            Target::Inline(surface) => Some(surface),
            Target::Thread(_) => None,
        }
    }

    // Configures the surface as `config`, on the present thread when it
    // owns the surface. False when the renderer has no GPU side.
    pub(super) fn configure(
        &mut self,
        renderer: &mut WgpuRenderer,
        config: &wgpu::SurfaceConfiguration,
    ) -> bool {
        let configured = match &self.target {
            Target::Inline(surface) => {
                let Some(device) = renderer.try_device() else {
                    self.configured_extent = None;
                    return false;
                };
                surface.configure(device, config);
                true
            }
            Target::Thread(_) => {
                self.reconfigure_on_return |= self
                    .moving
                    .is_some_and(|(mode, _)| mode == PresentMode::Inline);
                renderer
                    .present_thread()
                    .is_some_and(|thread| thread.configure(config.clone()))
            }
        };
        self.configured_extent = configured.then_some((config.width, config.height));
        configured
    }
}

// Hands `surface` to a present thread the renderer starts on the host's
// GPU, as the window opens; the renderer builds its GPU side anew on that
// thread. Inline again when the thread does not start.
fn on_thread(
    renderer: &mut WgpuRenderer,
    surface: wgpu::Surface<'static>,
    host: &PresentHost<'_>,
) -> Target {
    let target = host.target();
    if let Err(error) =
        renderer.init_gpu_threaded(target.clone(), host.waker(), Some(clock()), None)
    {
        log::error!("present thread unavailable, presenting inline: {error:?}");
        surface.configure(&host.gpu.device, host.config);
        renderer.init_gpu(target);
        return Target::Inline(surface);
    }
    let Some(thread) = renderer.present_thread() else {
        surface.configure(&host.gpu.device, host.config);
        renderer.init_gpu(target);
        return Target::Inline(surface);
    };
    thread.replace_surface(surface, host.config.clone());
    Target::Thread(PublishedFrames(VecDeque::with_capacity(2)))
}

impl PublishedFrames {
    pub(super) fn publish(
        &mut self,
        renderer: &mut WgpuRenderer,
        (started_at, after_update, input_at): (Instant, Instant, Option<Instant>),
        (width, height): (u32, u32),
    ) -> PublishOutcome {
        let outcome = renderer.publish_frame(width, height);
        if outcome == PublishOutcome::Published {
            self.0.push_back(PublishedFrame {
                id: renderer.last_published_frame_id(),
                started_at,
                input_at,
                after_update,
                published_at: Instant::now(),
                returned: None,
            });
        }
        outcome
    }

    // Notes what the thread made of each frame it returned. A frame older
    // than one it returned, and not returned itself, never ran.
    fn drain(&mut self, renderer: &mut WgpuRenderer) {
        let frames = &mut self.0;
        renderer.drain_present_returns_with(&mut |id, outcome, timings| {
            for frame in frames.iter_mut().take_while(|frame| frame.id <= id) {
                if frame.id == id {
                    frame.returned = Some((outcome, timings));
                } else if frame.returned.is_none() {
                    frame.returned = Some((PresentOutcome::NotRun, timings));
                }
            }
        });
    }

    // The oldest frame, once the thread returned it.
    fn take_returned(&mut self) -> Option<PublishedFrame> {
        self.0
            .front()
            .is_some_and(|frame| frame.returned.is_some())
            .then(|| self.0.pop_front())
            .flatten()
    }
}

impl PublishedFrame {
    // What the thread made of the frame.
    pub(super) fn outcome(&self) -> Option<PresentOutcome> {
        self.returned.map(|(outcome, _)| outcome)
    }

    // Logs the frame in the desktop frame telemetry once it presented, and
    // returns when its draw ended on the thread and its work on both
    // threads, as the loop would do it inline.
    pub(super) fn report_presented(&self) -> Option<(Instant, Duration)> {
        let (PresentOutcome::Presented, timings) = self.returned? else {
            return None;
        };
        let after_acquire = instant_at(timings.after_acquire_ns);
        let after_render = instant_at(timings.after_render_ns);
        log_thread_frame_telemetry(
            (self.started_at, self.input_at),
            [
                self.after_update,
                self.published_at,
                after_acquire,
                after_render,
                instant_at(timings.after_present_ns),
            ],
        );
        let work = self.published_at.duration_since(self.started_at)
            + after_render.saturating_duration_since(after_acquire);
        Some((after_render, work))
    }
}

fn clock() -> Arc<dyn Fn() -> i64 + Send + Sync> {
    Arc::new(clock_nanos)
}

fn clock_origin() -> Instant {
    static ORIGIN: OnceLock<Instant> = OnceLock::new();
    *ORIGIN.get_or_init(Instant::now)
}

fn clock_nanos() -> i64 {
    i64::try_from(clock_origin().elapsed().as_nanos()).unwrap_or(i64::MAX)
}

fn instant_at(nanos: i64) -> Instant {
    clock_origin() + Duration::from_nanos(u64::try_from(nanos).unwrap_or(0))
}
