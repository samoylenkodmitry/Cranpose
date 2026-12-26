use std::{
    cell::{Cell, OnceCell},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use cranpose_app_shell::{AppShell, PlatformFrameDriver};
use cranpose_render_wgpu::{PresentObserver, WgpuRenderer};

use super::{
    display_timing::DisplayTimingObserver,
    event_loop::earliest_android_poll_timeout,
    loss_drill::{FrameLoss, FrameLossObserver},
};
use crate::{
    displayed_frame::DisplayedFrame,
    frame_pacer::{EarlyTick, FramePacer, FrameStartMode, VsyncWake, untaken_tick},
    gpu_loss::{LossDrill, LossSignal},
};

pub(super) struct AndroidFrameDriver {
    need_frame: Arc<AtomicBool>,
    app_waker: android_activity::AndroidAppWaker,
    loop_thread: std::thread::ThreadId,
    next_deadline: Cell<Option<Instant>>,
    clock_anchor: (i64, Instant),
    last_frame_timestamp: Cell<Option<i64>>,
    vsync_available: Cell<bool>,
    displayed_tx: std::sync::mpsc::Sender<DisplayedFrame>,
    displayed_rx: std::sync::mpsc::Receiver<DisplayedFrame>,
    frame_loss: OnceCell<Arc<FrameLoss>>,
}

// Where a present thread reports the frames that reached the screen.
pub(super) struct PresentReports {
    displayed: std::sync::mpsc::Sender<DisplayedFrame>,
    frame_loss: Option<Arc<FrameLoss>>,
}

impl PresentReports {
    // Watches the presents `device` makes and reports when frames reached the
    // screen, if the device can say.
    pub(super) fn of(self, device: &Arc<wgpu::Device>) -> Option<Box<dyn PresentObserver>> {
        let observer = DisplayTimingObserver::new(Arc::clone(device), self.displayed)
            .map(|observer| -> Box<dyn PresentObserver> { Box::new(observer) });
        let Some(loss) = self.frame_loss else {
            return observer;
        };
        Some(Box::new(FrameLossObserver { loss, observer }))
    }
}

impl AndroidFrameDriver {
    pub(super) fn new(app_waker: android_activity::AndroidAppWaker) -> Self {
        let (displayed_tx, displayed_rx) = std::sync::mpsc::channel();
        Self {
            need_frame: Arc::new(AtomicBool::new(false)),
            app_waker,
            loop_thread: std::thread::current().id(),
            next_deadline: Cell::new(None),
            clock_anchor: (super::frame_telemetry::monotonic_nanos(), Instant::now()),
            last_frame_timestamp: Cell::new(None),
            vsync_available: Cell::new(true),
            displayed_tx,
            displayed_rx,
            frame_loss: OnceCell::new(),
        }
    }

    // The device loss drill the launch asks for. It loses the device within a
    // frame of every present thread that starts after this call.
    pub(super) fn loss_drill(&self, signal: &LossSignal) -> LossDrill {
        LossDrill::from_launch_args(|| {
            let lose = signal.handler(super::services::wake_native_loop);
            let loss = Arc::clone(
                self.frame_loss
                    .get_or_init(|| Arc::new(FrameLoss::new(lose))),
            );
            Arc::new(move || loss.lose_in_a_frame())
        })
    }

    pub(super) fn present_reports(&self) -> PresentReports {
        PresentReports {
            displayed: self.displayed_tx.clone(),
            frame_loss: self.frame_loss.get().cloned(),
        }
    }

    /// Hands every frame the display has reported since the last call to
    /// `pacer`.
    pub(super) fn pace_displayed_frames(
        &self,
        pacer: &mut FramePacer,
        telemetry: &mut super::frame_telemetry::AndroidFrameTelemetry,
    ) {
        for frame in self.displayed_rx.try_iter() {
            pacer.record_displayed(&frame, vsync_period_ns());
            telemetry.note_shown(&frame);
        }
    }

    fn raise_frame_request(
        need_frame: &AtomicBool,
        app_waker: &android_activity::AndroidAppWaker,
        loop_thread: std::thread::ThreadId,
    ) {
        need_frame.store(true, Ordering::Relaxed);
        if std::thread::current().id() != loop_thread {
            app_waker.wake();
        }
    }

    pub(super) fn frame_waker(&self) -> impl Fn() + Send + Sync + 'static {
        let need_frame = Arc::clone(&self.need_frame);
        let app_waker = self.app_waker.clone();
        let loop_thread = self.loop_thread;
        move || Self::raise_frame_request(&need_frame, &app_waker, loop_thread)
    }

    pub(super) fn vsync_waker(&self) -> impl Fn() + Send + Sync + 'static {
        let need_frame = Arc::clone(&self.need_frame);
        let app_waker = self.app_waker.clone();
        move || {
            need_frame.store(true, Ordering::Relaxed);
            app_waker.wake();
        }
    }

    pub(super) fn frame_requested(&self) -> bool {
        self.need_frame.load(Ordering::Relaxed)
    }

    pub(super) fn take_frame_request(&self) -> bool {
        self.need_frame.swap(false, Ordering::Relaxed)
    }

    fn deadline_timeout(&self) -> Option<Duration> {
        self.next_deadline.get().map(duration_until_frame_deadline)
    }

    // Asks for a wake at the next vsync. Returns how long the loop waits at
    // most, where no callback wakes it.
    pub(super) fn request_vsync(
        &self,
        pacer: &FramePacer,
        mode: FrameStartMode,
    ) -> Option<Duration> {
        let now_ns = super::frame_telemetry::monotonic_nanos();
        let vsync_ns = super::vsync::last_vsync_ns();
        if self.vsync_available.get()
            && let VsyncWake::At(at_ns) =
                pacer.vsync_wake(now_ns, vsync_ns, vsync_period_ns(), mode)
        {
            return Some(duration_until_ns(now_ns, at_ns));
        }
        let available = super::vsync::request_wake_at_next_vsync();
        self.vsync_available.set(available);
        (!available).then(|| {
            let next_ns = self
                .fallback_frame_timestamp(now_ns)
                .saturating_add(vsync_period_ns());
            duration_until_ns(now_ns, next_ns)
        })
    }

    // Asks for the wake that the app needs next. Returns whether it waits for
    // a tick of the frame clock, and how long the loop then waits at most.
    pub(super) fn schedule_frame(
        &self,
        shell: &AppShell<WgpuRenderer>,
        pacer: &FramePacer,
        mode: FrameStartMode,
    ) -> (bool, Option<Duration>) {
        if shell.schedule_platform_frame(self).needs_frame {
            return (true, self.request_vsync(pacer, mode));
        }
        if shell.needs_update_without_frame() {
            self.clear_wake();
            self.request_frame();
        }
        (false, None)
    }

    fn early_tick(&self, pacer: &FramePacer, now_ns: i64) -> Option<EarlyTick> {
        let vsync_ns = super::vsync::last_vsync_ns();
        pacer.early_tick(
            now_ns,
            self.last_frame_timestamp.get(),
            vsync_ns,
            vsync_period_ns(),
        )
    }

    // Asks for the wake that the next frame of `shell`, the shell on screen,
    // needs. Returns how long the loop waits at most for it.
    pub(super) fn schedule_next_frame(
        &self,
        shell: Option<&AppShell<WgpuRenderer>>,
        pacer: &FramePacer,
        mode: FrameStartMode,
    ) -> Option<Duration> {
        let (tick_wanted, vsync_timeout) = match shell {
            Some(shell) => self.schedule_frame(shell, pacer, mode),
            None => {
                self.clear_wake();
                (false, None)
            }
        };
        let early_tick = (tick_wanted && mode == FrameStartMode::Regular)
            .then(|| self.early_tick_timeout(pacer))
            .flatten();
        earliest_android_poll_timeout(
            earliest_android_poll_timeout(self.deadline_timeout(), early_tick),
            vsync_timeout,
        )
    }

    // How long the loop waits for the tick of a frame that starts before its
    // vsync; `None` when the vsync callback ticks.
    fn early_tick_timeout(&self, pacer: &FramePacer) -> Option<Duration> {
        let now_ns = super::frame_telemetry::monotonic_nanos();
        self.early_tick(pacer, now_ns).map(|tick| match tick {
            EarlyTick::Due(_) => Duration::ZERO,
            EarlyTick::At(at_ns) => duration_until_ns(now_ns, at_ns),
        })
    }

    fn fallback_frame_timestamp(&self, now_ns: i64) -> i64 {
        let period = vsync_period_ns();
        let elapsed = now_ns.saturating_sub(self.clock_anchor.0).max(0);
        self.clock_anchor
            .0
            .saturating_add(elapsed / period * period)
    }

    pub(super) fn dispatch_vsync(&self, shell: &mut AppShell<WgpuRenderer>, pacer: &FramePacer) {
        shell.run_pending_tasks();
        let now_ns = super::frame_telemetry::monotonic_nanos();
        let last_ns = self.last_frame_timestamp.get();
        let tick = if self.vsync_available.get() {
            let vsync_ns = super::vsync::last_vsync_ns();
            pacer.tick_ns(now_ns, last_ns, vsync_ns, vsync_period_ns())
        } else {
            untaken_tick(self.fallback_frame_timestamp(now_ns), last_ns)
        };
        if let Some(timestamp) = tick {
            self.tick(timestamp, shell, pacer);
        }
    }

    // Ticks for the frame that `pacer` just started, where the callback of its
    // vsync did not.
    pub(super) fn tick_started_frame(
        &self,
        shell: &mut AppShell<WgpuRenderer>,
        pacer: &FramePacer,
    ) {
        let last_ns = self.last_frame_timestamp.get();
        let vsync_ns = super::vsync::last_vsync_ns();
        if let Some(timestamp) = pacer.started_tick_ns(last_ns, vsync_ns, vsync_period_ns()) {
            self.tick(timestamp, shell, pacer);
        }
    }

    fn tick(&self, timestamp: i64, shell: &mut AppShell<WgpuRenderer>, pacer: &FramePacer) {
        let Some(delta) = timestamp.checked_sub(self.clock_anchor.0) else {
            return;
        };
        let duration = Duration::from_nanos(delta.unsigned_abs());
        let instant = if delta >= 0 {
            self.clock_anchor.1.checked_add(duration)
        } else {
            self.clock_anchor.1.checked_sub(duration)
        };
        if let Some(instant) = instant {
            self.last_frame_timestamp.set(Some(timestamp));
            shell.dispatch_frame_at(instant);
            self.schedule_frame(shell, pacer, FrameStartMode::Regular);
        }
    }
}

impl PlatformFrameDriver for AndroidFrameDriver {
    fn request_frame(&self) {
        Self::raise_frame_request(&self.need_frame, &self.app_waker, self.loop_thread);
    }

    fn request_wake_at(&self, deadline: Instant) {
        self.next_deadline.set(Some(deadline));
    }

    fn clear_wake(&self) {
        self.next_deadline.set(None);
    }
}

/// The display's refresh period: what the display reports, else what the
/// vsync callbacks have measured, else 60 Hz.
pub(super) fn vsync_period_ns() -> i64 {
    match super::frame_telemetry::vsync_period_ns() {
        reported if reported > 0 => reported,
        _ => super::vsync::observed_vsync_period_ns().unwrap_or(16_666_667),
    }
}

pub(super) fn duration_until_frame_deadline(deadline: Instant) -> Duration {
    deadline
        .checked_duration_since(Instant::now())
        .unwrap_or(Duration::ZERO)
}

// How long a frame waits for a start that is not on the vsync; `None` when the
// vsync callback is the wake.
pub(super) fn pacer_wake_timeout(pacer: &FramePacer) -> Option<Duration> {
    let now_ns = super::frame_telemetry::monotonic_nanos();
    pacer
        .wake_ns(now_ns, super::vsync::last_vsync_ns(), vsync_period_ns())
        .map(|wake_ns| duration_until_ns(now_ns, wake_ns))
}

pub(super) fn duration_until_ns(now_ns: i64, at_ns: i64) -> Duration {
    Duration::from_nanos(u64::try_from(at_ns.saturating_sub(now_ns)).unwrap_or(0))
}
