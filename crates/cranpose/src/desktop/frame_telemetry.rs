//! The desktop frame telemetry: one log line a frame with the time each
//! phase took, when `CRANPOSE_DESKTOP_FRAME_TELEMETRY_MS` asks for it, and
//! the time from the oldest input the frame composed to its present.

use std::time::Instant;

use winit::event::WindowEvent;

const DEFAULT_DESKTOP_FRAME_TELEMETRY_THRESHOLD_MS: f64 = 4.0;

// When the oldest input arrived that no frame composed yet, and the oldest
// one the frame begun last composed.
#[derive(Default)]
pub(super) struct FrameInputs {
    pending: Option<Instant>,
    frame: Option<Instant>,
}

impl FrameInputs {
    // Notes the arrival of an input event while the telemetry is on.
    pub(super) fn note(&mut self, event: &WindowEvent) {
        let input = matches!(
            event,
            WindowEvent::PointerMoved { .. }
                | WindowEvent::PointerButton { .. }
                | WindowEvent::MouseWheel { .. }
                | WindowEvent::KeyboardInput { .. }
        );
        if input && self.pending.is_none() && desktop_frame_telemetry_threshold_ms().is_some() {
            self.pending = Some(Instant::now());
        }
    }

    // Starts a frame, which composes every input that arrived before it.
    pub(super) fn begin_frame(&mut self) -> Instant {
        self.frame = self.pending.take();
        Instant::now()
    }

    // The arrival of the oldest input the frame begun last composed, once.
    pub(super) fn take(&mut self) -> Option<Instant> {
        self.frame.take()
    }
}

fn input_field(input_at: Option<Instant>, after_present: Instant) -> String {
    input_at.map_or_else(String::new, |at| {
        let ms = after_present.saturating_duration_since(at).as_secs_f64() * 1000.0;
        format!(" input_ms={ms:.2}")
    })
}

fn desktop_frame_telemetry_threshold_ms() -> Option<f64> {
    let diagnostics = &cranpose_core::DIAGNOSTICS;
    diagnostics
        .desktop_frame_telemetry_ms
        .threshold_ms()
        .or_else(|| {
            diagnostics
                .desktop_frame_telemetry
                .is_set()
                .then_some(DEFAULT_DESKTOP_FRAME_TELEMETRY_THRESHOLD_MS)
        })
}

pub(super) fn log_desktop_frame_telemetry(
    (frame_start, input_at): (Instant, Option<Instant>),
    after_update: Instant,
    after_acquire: Instant,
    after_render: Instant,
    after_present: Instant,
    label: &str,
) {
    let Some(threshold_ms) = desktop_frame_telemetry_threshold_ms() else {
        return;
    };

    let total_ms = after_present.duration_since(frame_start).as_secs_f64() * 1000.0;
    if total_ms < threshold_ms {
        return;
    }

    let update_ms = after_update.duration_since(frame_start).as_secs_f64() * 1000.0;
    let acquire_ms = after_acquire.duration_since(after_update).as_secs_f64() * 1000.0;
    let render_ms = after_render.duration_since(after_acquire).as_secs_f64() * 1000.0;
    let present_ms = after_present.duration_since(after_render).as_secs_f64() * 1000.0;
    log::warn!(
        "[desktop-frame-telemetry:{label}] total_ms={total_ms:.2} update_ms={update_ms:.2} acquire_ms={acquire_ms:.2} render_ms={render_ms:.2} present_ms={present_ms:.2}{}",
        input_field(input_at, after_present),
    );
}

// A frame the present thread drew: the loop's update, the packet it
// published, the wait for and take of the thread's image, the draw, the
// present and the time since the present when the loop logs it.
pub(super) fn log_thread_frame_telemetry(
    (frame_start, input_at): (Instant, Option<Instant>),
    [
        after_update,
        published,
        after_acquire,
        after_render,
        after_present,
    ]: [Instant; 5],
) {
    let Some(threshold_ms) = desktop_frame_telemetry_threshold_ms() else {
        return;
    };
    let ms = |from: Instant, to: Instant| to.saturating_duration_since(from).as_secs_f64() * 1000.0;
    let total_ms = ms(frame_start, after_present);
    if total_ms < threshold_ms {
        return;
    }
    log::warn!(
        "[desktop-frame-telemetry:primary-thread] total_ms={total_ms:.2} update_ms={:.2} publish_ms={:.2} acquire_ms={:.2} render_ms={:.2} present_ms={:.2} age_ms={:.2}{}",
        ms(frame_start, after_update),
        ms(after_update, published),
        ms(published, after_acquire),
        ms(after_acquire, after_render),
        ms(after_render, after_present),
        ms(after_present, Instant::now()),
        input_field(input_at, after_present),
    );
}
