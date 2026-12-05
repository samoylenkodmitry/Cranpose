//! Screenshots of a display on macOS through ScreenCaptureKit, the backend of
//! `cranpose_services::screen_capture`. A screenshot leaves the
//! application's own windows out, so an overlay or a result window never
//! shows in it. The person grants Screen Recording the first time; until
//! then each screenshot ends in a `Failed` event.
#![expect(unsafe_code, reason = "Objective-C messages to ScreenCaptureKit")]

use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};

use block2::RcBlock;
use cranpose_services::{
    ScreenCapture, ScreenCaptureConfig, ScreenCaptureError, ScreenCaptureEvent, ScreenCaptureKind,
    ScreenCaptureState, ScreenId, publish_screen_capture_event, set_platform_screen_capture,
};
use objc2::{AllocAnyThread, rc::Retained, runtime::AnyClass};
use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep};
use objc2_core_graphics::{CGImage, CGMainDisplayID};
use objc2_foundation::{NSArray, NSDictionary, NSError};
use objc2_screen_capture_kit::{
    SCContentFilter, SCRunningApplication, SCScreenshotManager, SCShareableContent,
    SCStreamConfiguration,
};

// Registers the backend where the system has `SCScreenshotManager`, which
// came with macOS 14.
pub(crate) fn register() {
    if AnyClass::get(c"SCScreenshotManager").is_some() {
        set_platform_screen_capture(Arc::new(MacScreenCapture {
            busy: Arc::new(AtomicBool::new(false)),
        }));
    }
}

struct MacScreenCapture {
    busy: Arc<AtomicBool>,
}

impl ScreenCapture for MacScreenCapture {
    fn state(&self) -> ScreenCaptureState {
        if self.busy.load(Ordering::Acquire) {
            ScreenCaptureState::CapturingScreenshot
        } else {
            ScreenCaptureState::Idle
        }
    }

    fn take_screenshot(&self, config: ScreenCaptureConfig) -> Result<(), ScreenCaptureError> {
        if self.busy.swap(true, Ordering::AcqRel) {
            return Err(ScreenCaptureError::Busy);
        }
        publish_screen_capture_event(ScreenCaptureEvent::StateChanged(
            ScreenCaptureState::CapturingScreenshot,
        ));
        let busy = Arc::clone(&self.busy);
        let handler = RcBlock::new(
            move |content: *mut SCShareableContent, error: *mut NSError| {
                // SAFETY: ScreenCaptureKit passes the content or the error,
                // alive for the call.
                let started = match unsafe { content.as_ref() } {
                    Some(content) => capture(content, config, Arc::clone(&busy)),
                    None => Err(reason(error)),
                };
                if let Err(reason) = started {
                    finish(&busy, failed(reason));
                }
            },
        );
        // SAFETY: the block copies itself; it runs once on a queue of
        // ScreenCaptureKit's.
        unsafe { SCShareableContent::getShareableContentWithCompletionHandler(&handler) };
        Ok(())
    }

    fn start_recording(&self, _config: ScreenCaptureConfig) -> Result<(), ScreenCaptureError> {
        Err(ScreenCaptureError::Unsupported)
    }

    fn stop_recording(&self) -> Result<(), ScreenCaptureError> {
        Err(ScreenCaptureError::NotRecording)
    }
}

// Asks for the screenshot of the display `config` names, without the windows
// of this process. The image arrives on another of ScreenCaptureKit's queues.
fn capture(
    content: &SCShareableContent,
    config: ScreenCaptureConfig,
    busy: Arc<AtomicBool>,
) -> Result<(), String> {
    let wanted = config
        .screen
        .map_or_else(|| u64::from(CGMainDisplayID()), ScreenId::get);
    // SAFETY: the content lists the displays and applications it was made
    // with; none of these calls has preconditions.
    let (display, own) = unsafe {
        let display = content
            .displays()
            .iter()
            .find(|display| u64::from(display.displayID()) == wanted)
            .ok_or_else(|| format!("no display {wanted} to capture"))?;
        let pid = i32::try_from(std::process::id()).unwrap_or(i32::MAX);
        let own: Vec<Retained<SCRunningApplication>> = content
            .applications()
            .iter()
            .filter(|application| application.processID() == pid)
            .collect();
        (display, own)
    };
    // SAFETY: the filter and the configuration are new objects configured
    // before the request that reads them.
    unsafe {
        let filter = SCContentFilter::initWithDisplay_excludingApplications_exceptingWindows(
            SCContentFilter::alloc(),
            &display,
            &NSArray::from_retained_slice(&own),
            &NSArray::new(),
        );
        let stream = SCStreamConfiguration::new();
        stream.setWidth(config.width as usize);
        stream.setHeight(config.height as usize);
        stream.setShowsCursor(false);
        let handler = RcBlock::new(move |image: *mut CGImage, error: *mut NSError| {
            // SAFETY: ScreenCaptureKit passes the image or the error, alive
            // for the call.
            let event = match image.as_ref() {
                Some(image) => match write_png(image) {
                    Ok(path) => ScreenCaptureEvent::ScreenshotReady { path },
                    Err(reason) => failed(reason),
                },
                None => failed(reason(error)),
            };
            finish(&busy, event);
        });
        SCScreenshotManager::captureImageWithFilter_configuration_completionHandler(
            &filter,
            &stream,
            Some(&handler),
        );
    }
    Ok(())
}

// Writes `image` as a PNG to the application's cache folder, where Android
// writes its screenshots too.
fn write_png(image: &CGImage) -> Result<String, String> {
    let bitmap = NSBitmapImageRep::initWithCGImage(NSBitmapImageRep::alloc(), image);
    // SAFETY: an empty dictionary asks for PNG's default properties.
    let data = unsafe {
        bitmap.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new())
    }
    .ok_or_else(|| "the screenshot could not be encoded as PNG".to_owned())?;
    let folder: PathBuf = cranpose_services::application_directories()
        .map_err(|error| format!("no cache folder for the screenshot: {error}"))?
        .cache
        .join("cranpose-captures");
    std::fs::create_dir_all(&folder).map_err(|error| error.to_string())?;
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_millis());
    let path = folder.join(format!("shot-{millis}.png"));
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

fn failed(reason: String) -> ScreenCaptureEvent {
    ScreenCaptureEvent::Failed {
        kind: ScreenCaptureKind::Screenshot,
        reason,
    }
}

fn finish(busy: &AtomicBool, event: ScreenCaptureEvent) {
    busy.store(false, Ordering::Release);
    publish_screen_capture_event(event);
}
