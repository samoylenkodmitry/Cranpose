//! Screenshots and live screen-sharing frames of a display on macOS through
//! ScreenCaptureKit, the backend of `cranpose_services::screen_capture`. A
//! capture holds every window the display shows, the application's own
//! included, as on the other platforms. The person grants Screen Recording the
//! first time; until then each capture ends in a `Failed` event.
#![expect(unsafe_code, reason = "Objective-C messages to ScreenCaptureKit")]

use std::{
    sync::{
        Arc,
        atomic::{AtomicU8, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use block2::RcBlock;
use cranpose_services::{
    FrameFormat, ScreenCapture, ScreenCaptureConfig, ScreenCaptureError, ScreenCaptureEvent,
    ScreenCaptureKind, ScreenCaptureState, ScreenFrame, ScreenId, clear_screen_frame,
    publish_screen_capture_event, publish_screen_frame, set_platform_screen_capture,
};
use objc2::{AllocAnyThread, rc::Retained, runtime::AnyClass};
use objc2_app_kit::{NSBitmapFormat, NSBitmapImageFileType, NSBitmapImageRep};
use objc2_core_graphics::{CGImage, CGMainDisplayID};
use objc2_foundation::{NSArray, NSDictionary, NSError};
use objc2_screen_capture_kit::{
    SCContentFilter, SCScreenshotManager, SCShareableContent, SCStreamConfiguration,
};

use crate::capabilities::Backend;

const MODE_IDLE: u8 = 0;
const MODE_SCREENSHOT: u8 = 1;
const MODE_STREAMING: u8 = 2;

#[doc(hidden)]
pub const SCREEN_CAPTURE: Backend = Backend::new(|_| register());

// Registers the backend where the system has `SCScreenshotManager`, which
// came with macOS 14.
fn register() {
    if AnyClass::get(c"SCScreenshotManager").is_some() {
        set_platform_screen_capture(Arc::new(MacScreenCapture {
            mode: Arc::new(AtomicU8::new(MODE_IDLE)),
            stream_gen: Arc::new(AtomicU64::new(0)),
            sequence: Arc::new(AtomicU64::new(0)),
        }));
    }
}

struct MacScreenCapture {
    mode: Arc<AtomicU8>,
    stream_gen: Arc<AtomicU64>,
    sequence: Arc<AtomicU64>,
}

struct SendRetained<T>(Retained<T>);

// SAFETY: `SCContentFilter` and `SCStreamConfiguration` use atomic Objective-C
// reference counting and are never mutated after construction before being
// passed to ScreenCaptureKit's thread-safe `SCScreenshotManager`.
unsafe impl<T> Send for SendRetained<T> {}
// SAFETY: Shared references only read immutable configuration state or call
// thread-safe ScreenCaptureKit APIs.
unsafe impl<T> Sync for SendRetained<T> {}

struct StreamLoopContext {
    filter: SendRetained<SCContentFilter>,
    stream_cfg: SendRetained<SCStreamConfiguration>,
    mode: Arc<AtomicU8>,
    stream_gen: Arc<AtomicU64>,
    active_gen: u64,
    sequence: Arc<AtomicU64>,
    interval: Duration,
    origin: Instant,
}

impl ScreenCapture for MacScreenCapture {
    fn state(&self) -> ScreenCaptureState {
        match self.mode.load(Ordering::Acquire) {
            MODE_SCREENSHOT => ScreenCaptureState::CapturingScreenshot,
            MODE_STREAMING => ScreenCaptureState::Streaming,
            _ => ScreenCaptureState::Idle,
        }
    }

    fn take_screenshot(&self, config: ScreenCaptureConfig) -> Result<(), ScreenCaptureError> {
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
        let handler = RcBlock::new(
            move |content: *mut SCShareableContent, error: *mut NSError| {
                // SAFETY: ScreenCaptureKit passes the content or the error,
                // alive for the call.
                let started = match unsafe { content.as_ref() } {
                    Some(content) => capture_shot(content, config, Arc::clone(&mode)),
                    None => Err(reason(error)),
                };
                if let Err(reason) = started {
                    finish(&mode, failed(ScreenCaptureKind::Screenshot, reason));
                }
            },
        );
        // SAFETY: the block copies itself; it runs once on a queue of
        // ScreenCaptureKit's.
        unsafe { SCShareableContent::getShareableContentWithCompletionHandler(&handler) };
        Ok(())
    }

    fn supports_stream(&self) -> bool {
        true
    }

    fn start_stream(&self, config: ScreenCaptureConfig) -> Result<(), ScreenCaptureError> {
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
        let active_gen = self
            .stream_gen
            .fetch_add(1, Ordering::AcqRel)
            .wrapping_add(1);
        publish_screen_capture_event(ScreenCaptureEvent::StateChanged(
            ScreenCaptureState::Streaming,
        ));
        let mode = Arc::clone(&self.mode);
        let stream_gen = Arc::clone(&self.stream_gen);
        let sequence = Arc::clone(&self.sequence);
        let interval = Duration::from_millis(1000 / u64::from(config.fps.clamp(1, 30)));
        let handler = RcBlock::new(
            move |content: *mut SCShareableContent, error: *mut NSError| {
                if stream_gen.load(Ordering::Acquire) != active_gen {
                    return;
                }
                // SAFETY: ScreenCaptureKit passes the content or the error,
                // alive for the call.
                let prepared = match unsafe { content.as_ref() } {
                    Some(content) => build_filter_and_config(content, config, CursorMode::Show),
                    None => Err(reason(error)),
                };
                match prepared {
                    Ok((filter, stream_cfg)) => {
                        let ctx = Arc::new(StreamLoopContext {
                            filter: SendRetained(filter),
                            stream_cfg: SendRetained(stream_cfg),
                            mode: Arc::clone(&mode),
                            stream_gen: Arc::clone(&stream_gen),
                            active_gen,
                            sequence: Arc::clone(&sequence),
                            interval,
                            origin: Instant::now(),
                        });
                        capture_stream_frame(ctx);
                    }
                    Err(reason) => {
                        if stream_gen.load(Ordering::Acquire) == active_gen {
                            finish(&mode, failed(ScreenCaptureKind::Stream, reason));
                        }
                    }
                }
            },
        );
        // SAFETY: the block copies itself; it runs once on a queue of
        // ScreenCaptureKit's.
        unsafe { SCShareableContent::getShareableContentWithCompletionHandler(&handler) };
        Ok(())
    }

    fn stop_stream(&self) -> Result<(), ScreenCaptureError> {
        if self
            .mode
            .compare_exchange(
                MODE_STREAMING,
                MODE_IDLE,
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .is_err()
        {
            return Err(ScreenCaptureError::NotStreaming);
        }
        self.stream_gen.fetch_add(1, Ordering::AcqRel);
        clear_screen_frame();
        publish_screen_capture_event(ScreenCaptureEvent::StateChanged(ScreenCaptureState::Idle));
        Ok(())
    }
}

#[derive(Clone, Copy)]
enum CursorMode {
    Hide,
    Show,
}

fn build_filter_and_config(
    content: &SCShareableContent,
    config: ScreenCaptureConfig,
    cursor: CursorMode,
) -> Result<(Retained<SCContentFilter>, Retained<SCStreamConfiguration>), String> {
    let wanted = config
        .screen
        .map_or_else(|| u64::from(CGMainDisplayID()), ScreenId::get);
    // SAFETY: the content lists the displays it was made with; none of these
    // calls has preconditions.
    let display = unsafe {
        content
            .displays()
            .iter()
            .find(|display| u64::from(display.displayID()) == wanted)
            .ok_or_else(|| format!("no display {wanted} to capture"))?
    };
    // SAFETY: the filter and the configuration are new objects configured
    // before the request that reads them.
    unsafe {
        let filter = SCContentFilter::initWithDisplay_excludingWindows(
            SCContentFilter::alloc(),
            &display,
            &NSArray::new(),
        );
        let stream = SCStreamConfiguration::new();
        stream.setWidth(config.width.max(2) as usize);
        stream.setHeight(config.height.max(2) as usize);
        stream.setShowsCursor(matches!(cursor, CursorMode::Show));
        Ok((filter, stream))
    }
}

// Asks for the screenshot of the display `config` names, with every window on
// it. The image arrives on another of ScreenCaptureKit's queues.
fn capture_shot(
    content: &SCShareableContent,
    config: ScreenCaptureConfig,
    mode: Arc<AtomicU8>,
) -> Result<(), String> {
    let (filter, stream) = build_filter_and_config(content, config, CursorMode::Hide)?;
    // SAFETY: `filter` and `stream` are valid configured ScreenCaptureKit
    // objects; the completion block handles either image or error.
    unsafe {
        let handler = RcBlock::new(move |image: *mut CGImage, error: *mut NSError| {
            // SAFETY: ScreenCaptureKit passes the image or the error, alive
            // for the call.
            let event = match image.as_ref() {
                Some(image) => match write_png(image) {
                    Ok(path) => ScreenCaptureEvent::ScreenshotReady { path },
                    Err(reason) => failed(ScreenCaptureKind::Screenshot, reason),
                },
                None => failed(ScreenCaptureKind::Screenshot, reason(error)),
            };
            finish(&mode, event);
        });
        SCScreenshotManager::captureImageWithFilter_configuration_completionHandler(
            &filter,
            &stream,
            Some(&handler),
        );
    }
    Ok(())
}

fn capture_stream_frame(ctx: Arc<StreamLoopContext>) {
    if ctx.stream_gen.load(Ordering::Acquire) != ctx.active_gen {
        return;
    }
    let tick_start = Instant::now();
    let ctx_cb = Arc::clone(&ctx);
    let handler = RcBlock::new(move |image: *mut CGImage, error: *mut NSError| {
        if ctx_cb.stream_gen.load(Ordering::Acquire) != ctx_cb.active_gen {
            return;
        }
        // SAFETY: ScreenCaptureKit passes the image or the error, alive for
        // the duration of this completion callback.
        match unsafe { image.as_ref() } {
            Some(image) => {
                if let Some((w, h, rgba)) = cgimage_to_rgba8(image) {
                    let seq = ctx_cb
                        .sequence
                        .fetch_add(1, Ordering::Relaxed)
                        .saturating_add(1);
                    let ts_ns =
                        u64::try_from(ctx_cb.origin.elapsed().as_nanos()).unwrap_or(u64::MAX);
                    if let Some(frame) =
                        ScreenFrame::new(w, h, FrameFormat::Rgba8, seq, ts_ns, rgba)
                    {
                        publish_screen_frame(frame);
                    }
                }
                let next_ctx = Arc::clone(&ctx_cb);
                let remaining = ctx_cb.interval.saturating_sub(tick_start.elapsed());
                if remaining.is_zero() {
                    capture_stream_frame(next_ctx);
                } else {
                    let _ = std::thread::Builder::new()
                        .name("cranpose-mac-screen-pace".to_owned())
                        .spawn(move || {
                            std::thread::sleep(remaining);
                            capture_stream_frame(next_ctx);
                        });
                }
            }
            None => {
                if ctx_cb.stream_gen.load(Ordering::Acquire) == ctx_cb.active_gen {
                    finish(
                        &ctx_cb.mode,
                        failed(ScreenCaptureKind::Stream, reason(error)),
                    );
                }
            }
        }
    });
    // SAFETY: `ctx.filter.0` and `ctx.stream_cfg.0` stay retained inside `ctx`
    // while the completion block is queued.
    unsafe {
        SCScreenshotManager::captureImageWithFilter_configuration_completionHandler(
            &ctx.filter.0,
            &ctx.stream_cfg.0,
            Some(&handler),
        );
    }
}

fn cgimage_to_rgba8(image: &CGImage) -> Option<(u32, u32, Vec<u8>)> {
    let bitmap = NSBitmapImageRep::initWithCGImage(NSBitmapImageRep::alloc(), image);
    if bitmap.isPlanar() || bitmap.bitsPerSample() != 8 {
        return None;
    }
    let width = usize::try_from(bitmap.pixelsWide()).ok()?;
    let height = usize::try_from(bitmap.pixelsHigh()).ok()?;
    let stride = usize::try_from(bitmap.bytesPerRow()).ok()?;
    let spp = usize::try_from(bitmap.samplesPerPixel()).ok()?;
    if width == 0 || height == 0 || !(spp == 3 || spp == 4) || stride < width * spp {
        return None;
    }
    let ptr = bitmap.bitmapData();
    if ptr.is_null() {
        return None;
    }
    let total = stride.checked_mul(height)?;
    // SAFETY: `bitmap` stays alive across this slice read; `bitmapData()`
    // points to `bytesPerRow * pixelsHigh` readable bytes.
    let src = unsafe { std::slice::from_raw_parts(ptr, total) };
    let format = bitmap.bitmapFormat();
    let alpha_first = format.contains(NSBitmapFormat::AlphaFirst);
    let little_endian_32 = format.contains(NSBitmapFormat::ThirtyTwoBitLittleEndian);
    let mut out = vec![0u8; width * height * 4];
    for y in 0..height {
        let src_row = &src[y * stride..y * stride + width * spp];
        let dst_row = &mut out[y * width * 4..(y + 1) * width * 4];
        copy_bitmap_row(src_row, dst_row, spp, alpha_first, little_endian_32);
    }
    Some((u32::try_from(width).ok()?, u32::try_from(height).ok()?, out))
}

fn copy_bitmap_row(
    src_row: &[u8],
    dst_row: &mut [u8],
    spp: usize,
    alpha_first: bool,
    little_endian_32: bool,
) {
    if spp == 3 {
        for (px, dst) in src_row
            .as_chunks::<3>()
            .0
            .iter()
            .zip(dst_row.as_chunks_mut::<4>().0)
        {
            *dst = [px[0], px[1], px[2], 255];
        }
        return;
    }
    for (px, dst) in src_row
        .as_chunks::<4>()
        .0
        .iter()
        .zip(dst_row.as_chunks_mut::<4>().0)
    {
        *dst = if little_endian_32 && alpha_first {
            [px[2], px[1], px[0], 255]
        } else if alpha_first {
            [px[1], px[2], px[3], 255]
        } else if little_endian_32 {
            [px[3], px[2], px[1], 255]
        } else {
            [px[0], px[1], px[2], 255]
        };
    }
}

// Writes `image` as a PNG at a new shot path.
fn write_png(image: &CGImage) -> Result<String, String> {
    let bitmap = NSBitmapImageRep::initWithCGImage(NSBitmapImageRep::alloc(), image);
    // SAFETY: an empty dictionary asks for PNG's default properties.
    let data = unsafe {
        bitmap.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new())
    }
    .ok_or_else(|| "the screenshot could not be encoded as PNG".to_owned())?;
    let path = crate::desktop::capture_files::shot_path()?;
    // SAFETY: nothing mutates the data while it is written out.
    std::fs::write(&path, unsafe { data.as_bytes_unchecked() })
        .map_err(|error| error.to_string())?;
    Ok(path.to_string_lossy().into_owned())
}

fn reason(error: *mut NSError) -> String {
    // SAFETY: ScreenCaptureKit passes a live error or none.
    match unsafe { error.as_ref() } {
        Some(error) => error.localizedDescription().to_string(),
        None => "ScreenCaptureKit gave no image and no error".to_owned(),
    }
}

fn failed(kind: ScreenCaptureKind, reason: String) -> ScreenCaptureEvent {
    ScreenCaptureEvent::Failed { kind, reason }
}

fn finish(mode: &AtomicU8, event: ScreenCaptureEvent) {
    mode.store(MODE_IDLE, Ordering::Release);
    publish_screen_capture_event(event);
}
