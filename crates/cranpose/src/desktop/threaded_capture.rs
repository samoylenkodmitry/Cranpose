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

impl Region {
    // The part of the region inside a picture of `width` by `height` pixels
    // whose origin is the desktop's. A display's region comes from rounded
    // logical sizes and can reach a pixel past the picture.
    #[cfg(target_os = "linux")]
    pub(crate) fn within(self, width: u32, height: u32) -> Option<Self> {
        let left = self.x.clamp(0, i32::try_from(width).ok()?);
        let top = self.y.clamp(0, i32::try_from(height).ok()?);
        let inside = Self {
            x: left,
            y: top,
            width: self.width.min(width - left.unsigned_abs()),
            height: self.height.min(height - top.unsigned_abs()),
        };
        (inside.width > 0 && inside.height > 0).then_some(inside)
    }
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
        let region = region(&config).map_err(ScreenCaptureError::Failed)?;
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

// The display `config` names, or the one at the desktop's origin when it names
// none, in physical pixels. Read on the calling thread, which holds the display
// list.
fn region(config: &ScreenCaptureConfig) -> Result<Region, String> {
    let screens = cranpose_services::screens();
    let screen = match config.screen {
        Some(id) => screens
            .iter()
            .find(|screen| screen.id == id)
            .ok_or_else(|| format!("no display {} to capture", id.get()))?,
        None => screens
            .iter()
            .find(|screen| screen.x == 0.0 && screen.y == 0.0)
            .or_else(|| screens.first())
            .ok_or("the desktop reports no display to capture")?,
    };
    let physical = |logical: f32| (logical * screen.scale).round();
    Ok(Region {
        x: physical(screen.x) as i32,
        y: physical(screen.y) as i32,
        width: physical(screen.width).max(1.0) as u32,
        height: physical(screen.height).max(1.0) as u32,
    })
}
