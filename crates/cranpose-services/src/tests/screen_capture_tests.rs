use std::sync::{
    Arc, Mutex, PoisonError,
    atomic::{AtomicBool, Ordering},
};

use super::*;

static TEST_LOCK: Mutex<()> = Mutex::new(());

struct FakeStreamBackend {
    streaming: AtomicBool,
}

impl FakeStreamBackend {
    fn new() -> Self {
        Self {
            streaming: AtomicBool::new(false),
        }
    }
}

impl ScreenCapture for FakeStreamBackend {
    fn state(&self) -> ScreenCaptureState {
        if self.streaming.load(Ordering::Acquire) {
            ScreenCaptureState::Streaming
        } else {
            ScreenCaptureState::Idle
        }
    }

    fn take_screenshot(&self, _config: ScreenCaptureConfig) -> Result<(), ScreenCaptureError> {
        Ok(())
    }

    fn supports_stream(&self) -> bool {
        true
    }

    fn start_stream(&self, _config: ScreenCaptureConfig) -> Result<(), ScreenCaptureError> {
        if self.streaming.swap(true, Ordering::AcqRel) {
            return Err(ScreenCaptureError::Busy);
        }
        publish_screen_capture_event(ScreenCaptureEvent::StateChanged(
            ScreenCaptureState::Streaming,
        ));
        Ok(())
    }

    fn stop_stream(&self) -> Result<(), ScreenCaptureError> {
        if !self.streaming.swap(false, Ordering::AcqRel) {
            return Err(ScreenCaptureError::NotStreaming);
        }
        publish_screen_capture_event(ScreenCaptureEvent::StateChanged(ScreenCaptureState::Idle));
        Ok(())
    }
}

#[test]
fn screen_frame_validation_and_stream_lifecycle() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    clear_platform_screen_capture();

    assert!(!screen_capture_stream_supported());
    assert_eq!(
        start_screen_capture_stream(ScreenCaptureConfig::default()),
        Err(ScreenCaptureError::Unsupported)
    );
    assert!(ScreenFrame::new(0, 2, FrameFormat::Rgba8, 1, 0, vec![]).is_none());
    assert!(ScreenFrame::new(2, 2, FrameFormat::Rgba8, 1, 0, vec![0; 12]).is_none());

    let rgb = ScreenFrame::new(2, 1, FrameFormat::Rgb8, 1, 42, vec![10, 20, 30, 40, 50, 60])
        .expect("valid rgb frame");
    assert_eq!(rgb.to_rgba8(), vec![10, 20, 30, 255, 40, 50, 60, 255]);

    set_platform_screen_capture(Arc::new(FakeStreamBackend::new()));
    assert!(screen_capture_stream_supported());
    assert_eq!(
        stop_screen_capture_stream(),
        Err(ScreenCaptureError::NotStreaming)
    );

    start_screen_capture_stream(ScreenCaptureConfig::default()).expect("start stream");
    assert_eq!(screen_capture_state(), ScreenCaptureState::Streaming);
    assert_eq!(
        start_screen_capture_stream(ScreenCaptureConfig::default()),
        Err(ScreenCaptureError::Busy)
    );

    let frame = ScreenFrame::new(2, 2, FrameFormat::Rgba8, 7, 1000, vec![0xAB; 16])
        .expect("valid rgba frame");
    publish_screen_frame(frame.clone());
    assert_eq!(latest_screen_frame().as_deref(), Some(&frame));

    stop_screen_capture_stream().expect("stop stream");
    assert_eq!(screen_capture_state(), ScreenCaptureState::Idle);
    assert!(latest_screen_frame().is_none());

    clear_platform_screen_capture();
}
