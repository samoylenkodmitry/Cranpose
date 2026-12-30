//! A screen capture backend that takes each screenshot or streams live frames
//! on a worker thread: the Linux and Windows backends of
//! `cranpose_services::screen_capture`.

use std::{
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use cranpose_services::{
    FrameFormat, ScreenCapture, ScreenCaptureConfig, ScreenCaptureError, ScreenCaptureEvent,
    ScreenCaptureKind, ScreenCaptureState, ScreenFrame, clear_screen_frame,
    publish_screen_capture_event, publish_screen_frame,
};

const MODE_IDLE: u8 = 0;
const MODE_SCREENSHOT: u8 = 1;
const MODE_STREAMING: u8 = 2;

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

pub(crate) type FrameGrabber = fn(Region) -> Result<(u32, u32, Vec<u8>), String>;

// A backend whose `shoot` writes the screenshot of a region and returns its
// path, and whose optional `grab_frame` captures raw RGBA8 frames for live
// streaming.
struct ThreadedScreenCapture {
    mode: Arc<AtomicU8>,
    stop_stream: Mutex<Option<Arc<AtomicBool>>>,
    sequence: Arc<AtomicU64>,
    shoot: fn(Region) -> Result<String, String>,
    grab_frame: Option<FrameGrabber>,
}

pub(crate) fn register(
    shoot: fn(Region) -> Result<String, String>,
    grab_frame: Option<FrameGrabber>,
) {
    cranpose_services::set_platform_screen_capture(Arc::new(ThreadedScreenCapture {
        mode: Arc::new(AtomicU8::new(MODE_IDLE)),
        stop_stream: Mutex::new(None),
        sequence: Arc::new(AtomicU64::new(0)),
        shoot,
        grab_frame,
    }));
}

impl ScreenCapture for ThreadedScreenCapture {
    fn state(&self) -> ScreenCaptureState {
        match self.mode.load(Ordering::Acquire) {
            MODE_SCREENSHOT => ScreenCaptureState::CapturingScreenshot,
            MODE_STREAMING => ScreenCaptureState::Streaming,
            _ => ScreenCaptureState::Idle,
        }
    }

    fn take_screenshot(&self, config: ScreenCaptureConfig) -> Result<(), ScreenCaptureError> {
        let region = region(&config).map_err(ScreenCaptureError::Failed)?;
        if self
            .mode
            .compare_exchange(
                MODE_IDLE,
                MODE_SCREENSHOT,
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .is_err()
        {
            return Err(ScreenCaptureError::Busy);
        }
        publish_screen_capture_event(ScreenCaptureEvent::StateChanged(
            ScreenCaptureState::CapturingScreenshot,
        ));
        let mode = Arc::clone(&self.mode);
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
                mode.store(MODE_IDLE, Ordering::Release);
                publish_screen_capture_event(event);
                publish_screen_capture_event(ScreenCaptureEvent::StateChanged(
                    ScreenCaptureState::Idle,
                ));
            });
        if let Err(error) = started {
            self.mode.store(MODE_IDLE, Ordering::Release);
            return Err(ScreenCaptureError::Failed(error.to_string()));
        }
        Ok(())
    }

    fn supports_stream(&self) -> bool {
        self.grab_frame.is_some()
    }

    fn start_stream(&self, config: ScreenCaptureConfig) -> Result<(), ScreenCaptureError> {
        let Some(grab_frame) = self.grab_frame else {
            return Err(ScreenCaptureError::Unsupported);
        };
        let region = region(&config).map_err(ScreenCaptureError::Failed)?;
        if self
            .mode
            .compare_exchange(
                MODE_IDLE,
                MODE_STREAMING,
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .is_err()
        {
            return Err(ScreenCaptureError::Busy);
        }
        let stop = Arc::new(AtomicBool::new(false));
        *self
            .stop_stream
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(Arc::clone(&stop));
        publish_screen_capture_event(ScreenCaptureEvent::StateChanged(
            ScreenCaptureState::Streaming,
        ));
        let mode = Arc::clone(&self.mode);
        let sequence = Arc::clone(&self.sequence);
        let interval = Duration::from_millis(1000 / u64::from(config.fps.clamp(1, 30)));
        let max_size = (config.width, config.height);
        let started = std::thread::Builder::new()
            .name("cranpose-screen-stream".to_owned())
            .spawn(move || {
                stream_loop(
                    region, max_size, interval, grab_frame, &stop, &mode, &sequence,
                );
            });
        if let Err(error) = started {
            self.mode.store(MODE_IDLE, Ordering::Release);
            *self
                .stop_stream
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = None;
            publish_screen_capture_event(ScreenCaptureEvent::StateChanged(
                ScreenCaptureState::Idle,
            ));
            return Err(ScreenCaptureError::Failed(error.to_string()));
        }
        Ok(())
    }

    fn stop_stream(&self) -> Result<(), ScreenCaptureError> {
        let stop = self
            .stop_stream
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        let Some(stop) = stop else {
            return Err(ScreenCaptureError::NotStreaming);
        };
        stop.store(true, Ordering::Release);
        self.mode.store(MODE_IDLE, Ordering::Release);
        clear_screen_frame();
        publish_screen_capture_event(ScreenCaptureEvent::StateChanged(ScreenCaptureState::Idle));
        Ok(())
    }
}

fn stream_loop(
    region: Region,
    max_size: (u32, u32),
    interval: Duration,
    grab_frame: FrameGrabber,
    stop: &AtomicBool,
    mode: &AtomicU8,
    sequence: &AtomicU64,
) {
    let origin = Instant::now();
    while !stop.load(Ordering::Acquire) {
        let tick_start = Instant::now();
        match grab_frame(region) {
            Ok((w, h, rgba)) => {
                if stop.load(Ordering::Acquire) {
                    break;
                }
                let (fw, fh, bytes) = fit_rgba(w, h, rgba, max_size.0, max_size.1);
                let seq = sequence.fetch_add(1, Ordering::Relaxed).saturating_add(1);
                let ts_ns = u64::try_from(origin.elapsed().as_nanos()).unwrap_or(u64::MAX);
                if let Some(frame) = ScreenFrame::new(fw, fh, FrameFormat::Rgba8, seq, ts_ns, bytes)
                {
                    publish_screen_frame(frame);
                }
            }
            Err(reason) => {
                if !stop.load(Ordering::Acquire) {
                    mode.store(MODE_IDLE, Ordering::Release);
                    publish_screen_capture_event(ScreenCaptureEvent::Failed {
                        kind: ScreenCaptureKind::Stream,
                        reason,
                    });
                }
                return;
            }
        }
        let elapsed = tick_start.elapsed();
        if let Some(remaining) = interval.checked_sub(elapsed) {
            std::thread::sleep(remaining);
        }
    }
}

fn fit_rgba(src_w: u32, src_h: u32, rgba: Vec<u8>, max_w: u32, max_h: u32) -> (u32, u32, Vec<u8>) {
    if max_w == 0 || max_h == 0 || (src_w <= max_w && src_h <= max_h) {
        return (src_w, src_h, rgba);
    }
    let scale_x = f64::from(max_w) / f64::from(src_w);
    let scale_y = f64::from(max_h) / f64::from(src_h);
    let scale = scale_x.min(scale_y);
    let dst_w = ((f64::from(src_w) * scale).round() as u32).max(2) & !1;
    let dst_h = ((f64::from(src_h) * scale).round() as u32).max(2) & !1;
    let (sw, sh, dw, dh) = (
        src_w as usize,
        src_h as usize,
        dst_w as usize,
        dst_h as usize,
    );
    let mut out = vec![0u8; dw * dh * 4];
    for dy in 0..dh {
        let sy = ((dy * sh) / dh).min(sh - 1);
        let src_row = &rgba[sy * sw * 4..(sy + 1) * sw * 4];
        let dst_row = &mut out[dy * dw * 4..(dy + 1) * dw * 4];
        for dx in 0..dw {
            let sx = ((dx * sw) / dw).min(sw - 1);
            dst_row[dx * 4..dx * 4 + 4].copy_from_slice(&src_row[sx * 4..sx * 4 + 4]);
        }
    }
    (dst_w, dst_h, out)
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
