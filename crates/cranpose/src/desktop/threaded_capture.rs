//! A screen capture backend that takes each screenshot on a thread of its
//! own: the Linux and Windows backends of `cranpose_services::screen_capture`.

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use cranpose_services::{
    ScreenCapture, ScreenCaptureConfig, ScreenCaptureError, ScreenCaptureEvent, ScreenCaptureKind,
    ScreenCaptureState, publish_screen_capture_event,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Region {
    pub(crate) x: i32,
    pub(crate) y: i32,
    pub(crate) width: u32,
    pub(crate) height: u32,
}

// A backend whose `shoot` writes the screenshot of a region and returns its
// path. It takes one screenshot at a time and records no video.
struct ThreadedScreenCapture {
    busy: Arc<AtomicBool>,
    shoot: fn(Region) -> Result<String, String>,
}

pub(crate) fn register(shoot: fn(Region) -> Result<String, String>) {
    cranpose_services::set_platform_screen_capture(Arc::new(ThreadedScreenCapture {
        busy: Arc::new(AtomicBool::new(false)),
        shoot,
    }));
}

impl ScreenCapture for ThreadedScreenCapture {
    fn state(&self) -> ScreenCaptureState {
        if self.busy.load(Ordering::Acquire) {
            ScreenCaptureState::CapturingScreenshot
        } else {
            ScreenCaptureState::Idle
        }
    }

    fn take_screenshot(&self, config: ScreenCaptureConfig) -> Result<(), ScreenCaptureError> {
        let region = region(&config).ok_or_else(|| {
            ScreenCaptureError::Failed("the desktop reports no display to capture".to_owned())
        })?;
        if self.busy.swap(true, Ordering::AcqRel) {
            return Err(ScreenCaptureError::Busy);
        }
        publish_screen_capture_event(ScreenCaptureEvent::StateChanged(
            ScreenCaptureState::CapturingScreenshot,
        ));
        let busy = Arc::clone(&self.busy);
        let shoot = self.shoot;
        let started = std::thread::Builder::new()
            .name("cranpose-screenshot".to_owned())
            .spawn(move || {
                let event = match shoot(region) {
                    Ok(path) => ScreenCaptureEvent::ScreenshotReady { path },
                    Err(reason) => ScreenCaptureEvent::Failed {
                        kind: ScreenCaptureKind::Screenshot,
                        reason,
                    },
                };
                busy.store(false, Ordering::Release);
                publish_screen_capture_event(event);
                publish_screen_capture_event(ScreenCaptureEvent::StateChanged(
                    ScreenCaptureState::Idle,
                ));
            });
        if let Err(error) = started {
            self.busy.store(false, Ordering::Release);
            return Err(ScreenCaptureError::Failed(error.to_string()));
        }
        Ok(())
    }

    fn start_recording(&self, _config: ScreenCaptureConfig) -> Result<(), ScreenCaptureError> {
        Err(ScreenCaptureError::Unsupported)
    }

    fn stop_recording(&self) -> Result<(), ScreenCaptureError> {
        Err(ScreenCaptureError::NotRecording)
    }
}

// The display `config` names, else the one at the desktop's origin, in
// physical pixels. Read on the calling thread, which holds the display list.
fn region(config: &ScreenCaptureConfig) -> Option<Region> {
    let screens = cranpose_services::screens();
    let screen = config
        .screen
        .and_then(|id| screens.iter().find(|screen| screen.id == id))
        .or_else(|| {
            screens
                .iter()
                .find(|screen| screen.x == 0.0 && screen.y == 0.0)
        })
        .or_else(|| screens.first())?;
    let physical = |logical: f32| (logical * screen.scale).round();
    Some(Region {
        x: physical(screen.x) as i32,
        y: physical(screen.y) as i32,
        width: physical(screen.width).max(1.0) as u32,
        height: physical(screen.height).max(1.0) as u32,
    })
}
