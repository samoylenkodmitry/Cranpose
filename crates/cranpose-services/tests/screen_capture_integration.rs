use std::sync::{Arc, Mutex};

use cranpose_services::{
    ScreenCapture, ScreenCaptureConfig, ScreenCaptureError, ScreenCaptureEvent, ScreenCaptureKind,
    ScreenCaptureState, clear_platform_screen_capture, drain_screen_capture_events,
    publish_screen_capture_event, screen_capture_changes, screen_capture_state,
    screen_capture_supported, set_platform_screen_capture, start_screen_capture_recording,
    stop_screen_capture_recording, take_screen_capture_screenshot,
};

static SERIAL: Mutex<()> = Mutex::new(());

struct FakeCapture {
    state: Mutex<ScreenCaptureState>,
}

impl FakeCapture {
    fn transition(
        &self,
        expected: ScreenCaptureState,
        next: ScreenCaptureState,
        mismatch: ScreenCaptureError,
    ) -> Result<(), ScreenCaptureError> {
        let mut state = self.state.lock().expect("lock state");
        if *state != expected {
            return Err(mismatch);
        }
        *state = next;
        drop(state);
        Ok(())
    }
}

impl ScreenCapture for FakeCapture {
    fn state(&self) -> ScreenCaptureState {
        *self.state.lock().expect("lock state")
    }

    fn take_screenshot(&self, _config: ScreenCaptureConfig) -> Result<(), ScreenCaptureError> {
        self.transition(
            ScreenCaptureState::Idle,
            ScreenCaptureState::CapturingScreenshot,
            ScreenCaptureError::Busy,
        )
    }

    fn start_recording(&self, _config: ScreenCaptureConfig) -> Result<(), ScreenCaptureError> {
        self.transition(
            ScreenCaptureState::Idle,
            ScreenCaptureState::Recording,
            ScreenCaptureError::Busy,
        )
    }

    fn stop_recording(&self) -> Result<(), ScreenCaptureError> {
        self.transition(
            ScreenCaptureState::Recording,
            ScreenCaptureState::Finalizing,
            ScreenCaptureError::NotRecording,
        )
    }
}

#[test]
fn screen_capture_reports_unsupported_when_unregistered_and_routes_events_when_installed() {
    let _guard = SERIAL.lock().expect("lock serial");
    clear_platform_screen_capture();
    assert!(!screen_capture_supported());
    assert_eq!(screen_capture_state(), ScreenCaptureState::Idle);
    assert_eq!(
        take_screen_capture_screenshot(ScreenCaptureConfig::default()),
        Err(ScreenCaptureError::Unsupported)
    );
    assert_eq!(
        start_screen_capture_recording(ScreenCaptureConfig::default()),
        Err(ScreenCaptureError::Unsupported)
    );
    assert_eq!(
        stop_screen_capture_recording(),
        Err(ScreenCaptureError::Unsupported)
    );

    let fake = Arc::new(FakeCapture {
        state: Mutex::new(ScreenCaptureState::Idle),
    });
    set_platform_screen_capture(fake);
    assert!(screen_capture_supported());

    let before = screen_capture_changes();
    start_screen_capture_recording(ScreenCaptureConfig::default()).expect("start recording");
    assert_eq!(screen_capture_state(), ScreenCaptureState::Recording);
    assert_eq!(
        take_screen_capture_screenshot(ScreenCaptureConfig::default()),
        Err(ScreenCaptureError::Busy)
    );
    stop_screen_capture_recording().expect("stop recording");
    publish_screen_capture_event(ScreenCaptureEvent::RecordingReady {
        path: "/cache/rec.mp4".into(),
        started_at_ns: 42,
        duration_ms: 1500,
    });
    publish_screen_capture_event(ScreenCaptureEvent::Failed {
        kind: ScreenCaptureKind::Screenshot,
        reason: "cancelled".into(),
    });
    assert!(screen_capture_changes() > before);
    let events = drain_screen_capture_events();
    assert_eq!(events.len(), 2);
    assert!(matches!(
        &events[0],
        ScreenCaptureEvent::RecordingReady {
            path,
            started_at_ns: 42,
            duration_ms: 1500
        } if path == "/cache/rec.mp4"
    ));
    assert!(drain_screen_capture_events().is_empty());
    clear_platform_screen_capture();
}
