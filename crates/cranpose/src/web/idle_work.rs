// Runs a web app's work in the browser's idle periods: between frames, the
// lazy list items its frames left beyond their viewports
// (`AppShell::run_idle_prefetch`), as Android composes them while it waits
// for a frame, and while the page asks for no frame, the pipeline builds that
// wait for one (`Renderer::build_while_idle`). `requestIdleCallback` says how
// long the browser's idle period lasts. A browser without it (Safari) runs
// the work from a zero-delay timeout after a frame, within the frame's
// interval, and looks again for builds from a timeout.

use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
    time::Duration,
};

use cranpose_app_shell::{AppShell, FrameSchedule};
use cranpose_render_common::Renderer;
use wasm_bindgen::{JsCast, closure::Closure};
use web_time::Instant;

use super::renderer::WebRenderer;

// Where the browser has no idle callbacks: how long after a frame's start
// the passes may run, a 60 Hz interval less a margin for the next frame.
const TIMEOUT_IDLE_BUDGET: Duration = Duration::from_millis(12);

// Maximum wait before an idle callback runs on browsers (such as Chrome on
// Android) that park bare `requestIdleCallback` once rAF stops.
const IDLE_CALLBACK_TIMEOUT_MS: u32 = 50;

// Where the browser has no idle callbacks: when a build that waits for the
// GPU process to link the last one looks again, as Chrome's longest idle
// period comes again.
const TIMEOUT_BUILD_POLL_MS: i32 = 50;
// Shorter poll while placeholders wait for a parallel GL link to finish.
const TIMEOUT_DEMANDED_POLL_MS: i32 = 16;

#[derive(Clone, Copy)]
pub(crate) enum PrefetchWork {
    Idle,
    Pending,
}

#[derive(Clone, Copy)]
enum IdleResume {
    IdleCallback,
    Timeout,
}

pub(crate) struct IdleWork {
    app: Weak<RefCell<AppShell<WebRenderer>>>,
    // Shared pending-work signal updated only when queues or link states change,
    // so steady frames with nothing pending do one cell read and zero borrows.
    #[cfg(feature = "renderer-wgpu")]
    pending_builds: Option<cranpose_render_wgpu::PendingBuildWork>,
    // Whether the page has asked for its next frame.
    frame_pending: Rc<Cell<bool>>,
    // Asks the browser for the next frame once a demanded pipeline lands.
    request_frame: Rc<dyn Fn()>,
    // Whether the app asked for nothing at its last frame's end: no frame,
    // no update and no timed event, so no animation waits behind a build.
    stands_still: Cell<bool>,
    queued: Cell<bool>,
}

impl IdleWork {
    pub(crate) fn new(
        app: &Rc<RefCell<AppShell<WebRenderer>>>,
        frame_pending: &Rc<Cell<bool>>,
        request_frame: &Rc<dyn Fn()>,
    ) -> Rc<Self> {
        #[cfg(feature = "renderer-wgpu")]
        let pending_builds = app.borrow_mut().renderer().pending_build_work();
        Rc::new(Self {
            app: Rc::downgrade(app),
            #[cfg(feature = "renderer-wgpu")]
            pending_builds,
            frame_pending: Rc::clone(frame_pending),
            request_frame: Rc::clone(request_frame),
            stands_still: Cell::new(false),
            queued: Cell::new(false),
        })
    }

    // Asks for an idle period or post-frame macrotask after the frame that
    // started at `frame_started`, when a lazy list waits or paced builds wait
    // to run outside `requestAnimationFrame`. Costs a single cell read with no
    // weak upgrade or app borrow when nothing is pending.
    pub(crate) fn queue_after_frame(
        self: &Rc<Self>,
        frame_started: Instant,
        schedule: FrameSchedule,
        prefetch: PrefetchWork,
    ) {
        let has_prefetch = matches!(prefetch, PrefetchWork::Pending);
        // A timed event that waits, as a trim at rest, leaves the app still.
        let stands_still = !schedule.needs_frame && !schedule.needs_update;
        self.stands_still.set(stands_still);
        if self.queued.get() {
            return;
        }
        let has_any_builds = self.has_any_pending_builds();
        let has_moving_builds = self.has_moving_builds_due();
        let holding = self.is_holding_frame();
        let needs_moving = !stands_still && has_moving_builds;
        let needs_idle = stands_still && (has_prefetch || has_any_builds);
        if !(holding || needs_moving || needs_idle || has_prefetch) {
            return;
        }
        let Some(window) = super::frame_host::window() else {
            return;
        };
        self.queued.set(true);
        if holding {
            self.ask_timeout(&window, 0, None);
            return;
        }
        if needs_moving {
            self.ask_timeout(&window, 0, Some(frame_started));
            return;
        }
        if !self.ask_idle_period(&window) {
            self.ask_timeout(&window, 0, Some(frame_started));
        }
    }

    // Asks the browser for its next idle period. `false` where it has no
    // idle callbacks.
    fn ask_idle_period(self: &Rc<Self>, window: &web_sys::Window) -> bool {
        let this = Rc::clone(self);
        let idle = Closure::once_into_js(move |deadline: web_sys::IdleDeadline| {
            let did_timeout = deadline.did_timeout();
            let remaining = if did_timeout {
                Duration::ZERO
            } else {
                Duration::from_secs_f64(deadline.time_remaining().max(0.0) / 1000.0)
            };
            let builds_wait = this.run(Instant::now() + remaining);
            // A list or a build still waiting gets the next idle period; an
            // expired idle callback never starts a synchronous build itself.
            if (builds_wait || this.has_prefetch_work()) && !this.queued.replace(true) {
                if builds_wait && this.wait_for_background_compiles(IdleResume::IdleCallback) {
                    return;
                }
                if let Some(window) = super::frame_host::window() {
                    if did_timeout
                        && builds_wait
                        && this.stands_still.get()
                        && !this.frame_pending.get()
                    {
                        let delay_ms = if this.awaits_pipelines() {
                            TIMEOUT_DEMANDED_POLL_MS
                        } else {
                            TIMEOUT_BUILD_POLL_MS
                        };
                        this.ask_timeout(&window, delay_ms, None);
                        return;
                    }
                    if this.ask_idle_period(&window) {
                        return;
                    }
                }
                this.queued.set(false);
            }
        });
        let options = web_sys::IdleRequestOptions::new();
        options.set_timeout(IDLE_CALLBACK_TIMEOUT_MS);
        window
            .request_idle_callback_with_options(idle.unchecked_ref(), &options)
            .is_ok()
    }

    // Runs the work from a timeout `delay_ms` from now, the passes until
    // 12 ms after the frame that started at `frame_started`, or with no
    // frame, 12 ms after the timeout fires.
    fn ask_timeout(
        self: &Rc<Self>,
        window: &web_sys::Window,
        delay_ms: i32,
        frame_started: Option<Instant>,
    ) {
        let this = Rc::clone(self);
        let timeout = Closure::once_into_js(move || {
            let started = frame_started.unwrap_or_else(Instant::now);
            let builds_wait = this.run(started + TIMEOUT_IDLE_BUDGET);
            // Only chain repeated timeouts while the page stands still; moving
            // scenes schedule one post-frame macrotask after each presented frame.
            if builds_wait && this.stands_still.get() && !this.queued.replace(true) {
                if this.wait_for_background_compiles(IdleResume::Timeout) {
                    return;
                }
                if let Some(window) = super::frame_host::window() {
                    let delay_ms = if this.awaits_pipelines() {
                        TIMEOUT_DEMANDED_POLL_MS
                    } else {
                        TIMEOUT_BUILD_POLL_MS
                    };
                    this.ask_timeout(&window, delay_ms, None);
                } else {
                    this.queued.set(false);
                }
            }
        });
        if window
            .set_timeout_with_callback_and_timeout_and_arguments_0(
                timeout.unchecked_ref(),
                delay_ms,
            )
            .is_err()
        {
            self.queued.set(false);
        }
    }

    // Runs the passes that fit before `deadline` and advances paced pipeline
    // builds and link completion reads strictly outside frame execution within
    // the remaining time before `deadline`.
    fn run(&self, deadline: Instant) -> bool {
        self.queued.set(false);
        let Some(app) = self.app.upgrade() else {
            return false;
        };
        let Ok(mut app) = app.try_borrow_mut() else {
            return false;
        };
        app.run_idle_prefetch(Some(deadline), |_| false);
        let budget = deadline.saturating_duration_since(Instant::now());
        let stands_still = self.stands_still.get();
        let builds_wait = if stands_still {
            !self.frame_pending.get() && app.renderer().build_while_idle(budget)
        } else {
            app.renderer().step_moving_builds(budget)
        };
        if app.renderer().needs_frame_warmup() {
            (self.request_frame)();
            self.stands_still.set(false);
            return false;
        }
        if stands_still {
            self.stands_still.set(builds_wait);
        }
        builds_wait
    }

    // Waits on in-flight WebGPU background compiles so the next idle step runs
    // as soon as the browser finishes instead of polling on a timer.
    fn wait_for_background_compiles(self: &Rc<Self>, resume: IdleResume) -> bool {
        #[cfg(feature = "renderer-wgpu")]
        if let Some(future) = self.app.upgrade().and_then(|app| {
            let mut app = app.try_borrow_mut().ok()?;
            app.renderer()
                .as_wgpu()?
                .try_device()?
                .when_background_compiles_idle()
        }) {
            let this = Rc::clone(self);
            wasm_bindgen_futures::spawn_local(async move {
                future.await;
                if !this.stands_still.get() && !this.has_prefetch_work() {
                    this.queued.set(false);
                    return;
                }
                let Some(window) = super::frame_host::window() else {
                    this.queued.set(false);
                    return;
                };
                if matches!(resume, IdleResume::IdleCallback) && this.ask_idle_period(&window) {
                    return;
                }
                this.ask_timeout(&window, 0, None);
            });
            return true;
        }
        #[cfg(not(feature = "renderer-wgpu"))]
        let _ = resume;
        false
    }

    fn awaits_pipelines(&self) -> bool {
        self.app.upgrade().is_some_and(|app| {
            app.try_borrow_mut()
                .is_ok_and(|mut app| app.renderer().awaits_pipelines())
        })
    }

    fn has_any_pending_builds(&self) -> bool {
        #[cfg(feature = "renderer-wgpu")]
        if let Some(work) = &self.pending_builds {
            return !work.is_empty();
        }
        false
    }

    fn has_moving_builds_due(&self) -> bool {
        #[cfg(feature = "renderer-wgpu")]
        if let Some(work) = &self.pending_builds {
            return work.needs_moving_step();
        }
        false
    }

    fn is_holding_frame(&self) -> bool {
        #[cfg(feature = "renderer-wgpu")]
        if let Some(work) = &self.pending_builds {
            return work.is_holding();
        }
        false
    }

    fn has_prefetch_work(&self) -> bool {
        self.app.upgrade().is_some_and(|app| {
            app.try_borrow()
                .is_ok_and(|app| app.has_idle_prefetch_work())
        })
    }
}
