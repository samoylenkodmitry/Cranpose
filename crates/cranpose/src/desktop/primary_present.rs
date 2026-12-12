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
    GpuTarget, NextBackend, PresentOutcome, PresentThread, PublishOutcome, WgpuRenderer,
};

use super::{
    SurfaceFrame, current_surface_texture,
    frame_telemetry::log_thread_frame_telemetry,
    present_choice::{PresentChoice, PresentMode},
};

pub(super) struct PrimaryPresent {
    target: Target,
    choice: PresentChoice,
    // The display's interval.
    interval: Duration,
    // The mode the frames asked for since the window last looked.
    wanted: Option<PresentMode>,
    // The mode a backend is prepared for, and how far it has come.
    moving: Option<(PresentMode, NextBackend)>,
    // Whether the window's surface took a configuration the present thread
    // may have missed as it handed the surface back.
    reconfigure_on_return: bool,
}

enum Target {
    Inline(wgpu::Surface<'static>),
    Thread(PublishedFrames),
}

// The frames on the present thread, oldest first: when each started and
// when its update ended and its packet left the loop.
pub(super) struct PublishedFrames(VecDeque<PublishedFrame>);

struct PublishedFrame {
    id: u64,
    started_at: Instant,
    input_at: Option<Instant>,
    after_update: Instant,
    published_at: Instant,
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
    // Presents `surface`, configured as `host.config`, where `choice` starts,
    // on a display that shows a frame each `interval`.
    pub(super) fn new(
        renderer: &mut WgpuRenderer,
        surface: wgpu::Surface<'static>,
        (choice, interval): (PresentChoice, Duration),
        host: &PresentHost<'_>,
    ) -> Self {
        let target = match choice.mode() {
            PresentMode::Inline => Target::Inline(surface),
            PresentMode::Thread => on_thread(renderer, surface, host),
        };
        Self {
            target,
            choice,
            interval,
            wanted: None,
            moving: None,
            reconfigure_on_return: false,
        }
    }

    fn mode(&self) -> PresentMode {
        match self.target {
            Target::Inline(_) => PresentMode::Inline,
            Target::Thread(_) => PresentMode::Thread,
        }
    }

    // Takes the next step of a move the frames asked for: prepares the
    // other backend, has it draw a warm frame, or hands it the surface once
    // it is warm. True when the window's frames moved.
    pub(super) fn step(&mut self, renderer: &mut WgpuRenderer, host: &PresentHost<'_>) -> bool {
        let mode = self.mode();
        match (self.wanted.take(), self.moving) {
            (Some(wanted), None) if wanted != mode => self.prepare(wanted, renderer, host),
            (Some(wanted), Some(_)) if wanted == mode => {
                renderer.cancel_next_backend();
                self.moving = None;
            }
            _ => {}
        }
        let Some((next, _)) = self.moving else {
            return false;
        };
        let started_at = Instant::now();
        let state = renderer.warm_next_backend(host.config);
        if state != NextBackend::Ready || self.moving != Some((next, NextBackend::Ready)) {
            log::info!(
                "[present-thread] {next:?} {state:?} ({:.2} ms on the loop)",
                started_at.elapsed().as_secs_f64() * 1000.0
            );
        }
        self.moving = (state != NextBackend::None).then_some((next, state));
        if state != NextBackend::Ready {
            return false;
        }
        let started_at = Instant::now();
        let moved = match next {
            PresentMode::Thread => self.adopt_thread(renderer, host.config),
            PresentMode::Inline => self.adopt_inline(renderer, host),
        };
        if moved {
            self.choice.switched(next);
            self.moving = None;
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

    fn adopt_inline(&mut self, renderer: &mut WgpuRenderer, host: &PresentHost<'_>) -> bool {
        let Some(surface) = renderer.adopt_inline() else {
            return false;
        };
        if std::mem::take(&mut self.reconfigure_on_return) {
            surface.configure(&host.gpu.device, host.config);
        }
        self.target = Target::Inline(surface);
        true
    }

    // Takes the surface back from the present thread, and drops a backend
    // prepared to take the frames, for a device that replaces a lost one:
    // the window presents inline on it, and moves to a thread the setting
    // pins once a thread is warm on it. A surface the thread does not hand
    // back is made anew on `instance`.
    pub(super) fn recall_surface(
        &mut self,
        renderer: &mut WgpuRenderer,
        instance: &wgpu::Instance,
        window: &Arc<dyn winit::window::Window>,
    ) {
        renderer.cancel_next_backend();
        self.moving = None;
        self.wanted = None;
        if let Target::Inline(_) = self.target {
            return;
        }
        let surface = renderer
            .present_thread()
            .and_then(PresentThread::return_surface);
        let surface = match surface {
            Some(surface) => surface,
            None => match instance.create_surface(Arc::clone(window)) {
                Ok(surface) => surface,
                Err(error) => {
                    log::error!("primary window: no surface after a device loss: {error}");
                    return;
                }
            },
        };
        self.target = Target::Inline(surface);
        self.choice.switched(PresentMode::Inline);
        self.wanted = self
            .choice
            .pinned()
            .filter(|mode| *mode == PresentMode::Thread);
    }

    // Notes the work of a frame the loop presented: its update and draw.
    pub(super) fn note_inline_frame(&mut self, work: Duration) {
        self.wanted = self.choice.note(work, self.interval).or(self.wanted);
    }

    pub(super) fn frames(&mut self) -> Option<&mut PublishedFrames> {
        match &mut self.target {
            Target::Inline(_) => None,
            Target::Thread(frames) => Some(frames),
        }
    }

    // Folds back the frames the thread returned and notes their work as
    // the loop would do it inline.
    pub(super) fn drain(&mut self, renderer: &mut WgpuRenderer) {
        let Target::Thread(frames) = &mut self.target else {
            return;
        };
        let (choice, interval, wanted) = (&mut self.choice, self.interval, &mut self.wanted);
        frames.drain(renderer, &mut |work| {
            *wanted = choice.note(work, interval).or(*wanted);
        });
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
        match &self.target {
            Target::Inline(surface) => {
                let Some(device) = renderer.try_device() else {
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
                    .is_some_and(|thread| thread.reconfigure(config.clone()))
            }
        }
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
            });
        }
        outcome
    }

    // Folds back what the thread returned, hands `on_work` each presented
    // frame's work on both threads and logs the frame in the desktop frame
    // telemetry.
    pub(super) fn drain(&mut self, renderer: &mut WgpuRenderer, on_work: &mut dyn FnMut(Duration)) {
        let frames = &mut self.0;
        renderer.drain_present_returns_with(&mut |id, outcome, timings| {
            while frames.front().is_some_and(|frame| frame.id < id) {
                frames.pop_front();
            }
            let Some(frame) = frames.pop_front().filter(|frame| frame.id == id) else {
                return;
            };
            if outcome == PresentOutcome::Presented {
                let after_acquire = instant_at(timings.after_acquire_ns);
                let after_render = instant_at(timings.after_render_ns);
                on_work(
                    frame.published_at.duration_since(frame.started_at)
                        + after_render.saturating_duration_since(after_acquire),
                );
                log_thread_frame_telemetry(
                    (frame.started_at, frame.input_at),
                    [
                        frame.after_update,
                        frame.published_at,
                        after_acquire,
                        after_render,
                        instant_at(timings.after_present_ns),
                    ],
                );
            }
        });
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
