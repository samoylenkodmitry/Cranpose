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

// Where the browser has no idle callbacks: when a build that waits for the
// GPU process to link the last one looks again, as Chrome's longest idle
// period comes again.
const TIMEOUT_BUILD_POLL_MS: i32 = 50;
// The longest wait for that look while the page rests on placeholders, in
// every browser: Chrome gave a page no idle period for 510 ms while its GPU
// process linked on a Mate 20 X.
const DEMANDED_POLL_MS: u8 = 8;

#[derive(Clone, Copy)]
enum IdleResume {
    IdleCallback,
    Timeout,
}

pub(crate) struct IdleWork {
    app: Weak<RefCell<AppShell<WebRenderer>>>,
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
        Rc::new(Self {
            app: Rc::downgrade(app),
            frame_pending: Rc::clone(frame_pending),
            request_frame: Rc::clone(request_frame),
            stands_still: Cell::new(false),
            queued: Cell::new(false),
        })
    }

    // Asks for an idle period after the frame that started at
    // `frame_started`, when a lazy list waits for one or the app's
    // `schedule` asks for nothing, which leaves builds no frame to run at.
    // One is asked at a time.
    pub(crate) fn queue_after_frame(
        self: &Rc<Self>,
        frame_started: Instant,
        schedule: FrameSchedule,
    ) {
        // A timed event that waits, as a trim at rest, leaves the app still.
        self.stands_still
            .set(!schedule.needs_frame && !schedule.needs_update);
        if self.queued.get() || !(self.stands_still.get() || self.has_prefetch_work()) {
            return;
        }
        let Some(window) = super::frame_host::window() else {
            return;
        };
        self.queued.set(true);
        if !self.ask_idle_period(&window) {
            self.ask_timeout(&window, 0, Some(frame_started));
        }
    }

    // Asks the browser for its next idle period, or for `DEMANDED_POLL_MS`
    // from now at the latest while the page rests on placeholders. `false`
    // where it has no idle callbacks.
    fn ask_idle_period(self: &Rc<Self>, window: &web_sys::Window) -> bool {
        let this = Rc::clone(self);
        let idle = Closure::once_into_js(move |deadline: web_sys::IdleDeadline| {
            let remaining = Duration::from_secs_f64(deadline.time_remaining().max(0.0) / 1000.0);
            let builds_wait = this.run(Instant::now() + remaining);
            // A list or a build still waiting gets the next idle period; a
            // timeout runs passes only after a frame, whose start bounds it.
            if (builds_wait || this.has_prefetch_work()) && !this.queued.replace(true) {
                if builds_wait && this.wait_for_background_compiles(IdleResume::IdleCallback) {
                    return;
                }
                if let Some(window) = super::frame_host::window()
                    && this.ask_idle_period(&window)
                {
                    return;
                }
                this.queued.set(false);
            }
        });
        let asked = if self.rests_on_placeholders() {
            let latest = web_sys::IdleRequestOptions::new();
            latest.set_timeout(DEMANDED_POLL_MS.into());
            window.request_idle_callback_with_options(idle.unchecked_ref(), &latest)
        } else {
            window.request_idle_callback(idle.unchecked_ref())
        };
        asked.is_ok()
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
            if this.run(started + TIMEOUT_IDLE_BUDGET) && !this.queued.replace(true) {
                if this.wait_for_background_compiles(IdleResume::Timeout) {
                    return;
                }
                if let Some(window) = super::frame_host::window() {
                    let delay_ms = if this.rests_on_placeholders() {
                        DEMANDED_POLL_MS.into()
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

    // Runs the passes that fit before `deadline` and, while the app stands
    // still, a build: whether builds still wait.
    fn run(&self, deadline: Instant) -> bool {
        self.queued.set(false);
        let Some(app) = self.app.upgrade() else {
            return false;
        };
        let Ok(mut app) = app.try_borrow_mut() else {
            return false;
        };
        app.run_idle_prefetch(Some(deadline), |_| false);
        // A frame asked for since runs first, and its end asks again.
        let builds_wait = self.stands_still.get()
            && !self.frame_pending.get()
            && app.renderer().build_while_idle(deadline);
        if app.renderer().needs_frame_warmup() {
            (self.request_frame)();
            self.stands_still.set(false);
            return false;
        }
        self.stands_still.set(builds_wait);
        builds_wait
    }

    // Waits on in-flight WebGPU background compiles so the next idle step runs
    // as soon as the browser finishes one instead of polling on a timer.
    fn wait_for_background_compiles(self: &Rc<Self>, resume: IdleResume) -> bool {
        #[cfg(feature = "renderer-wgpu")]
        if let Some(future) = self.app.upgrade().and_then(|app| {
            let mut app = app.try_borrow_mut().ok()?;
            app.renderer()
                .as_wgpu()?
                .try_device()?
                .when_background_compile_settles()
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

    fn rests_on_placeholders(&self) -> bool {
        self.stands_still.get()
            && self.app.upgrade().is_some_and(|app| {
                app.try_borrow_mut()
                    .is_ok_and(|mut app| app.renderer().awaits_pipelines())
            })
    }

    fn has_prefetch_work(&self) -> bool {
        self.app.upgrade().is_some_and(|app| {
            app.try_borrow()
                .is_ok_and(|app| app.has_idle_prefetch_work())
        })
    }
}
