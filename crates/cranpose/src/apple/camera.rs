#![expect(unsafe_code, reason = "Objective-C messages to Apple frameworks")]

use std::{
    slice,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    time::Duration,
};

use block2::RcBlock;
use cranpose_services::{
    Camera, CameraError, CameraFrame, CameraLens, CameraLenses, CameraState, CameraStill,
    FlashMode, FrameFormat, LensFacing, publish_camera_lenses, set_platform_camera,
};
use dispatch2::{DispatchQueue, DispatchRetained};
use objc2::{
    AllocAnyThread, define_class, msg_send,
    rc::Retained,
    runtime::{AnyObject, Bool, ProtocolObject},
};
#[cfg(target_os = "ios")]
use objc2::{runtime::AnyClass, sel};
use objc2_av_foundation::{
    AVAuthorizationStatus, AVCaptureConnection, AVCaptureDevice, AVCaptureDeviceDiscoverySession,
    AVCaptureDeviceInput, AVCaptureDevicePosition, AVCaptureDeviceType,
    AVCaptureDeviceTypeBuiltInWideAngleCamera, AVCaptureFocusMode, AVCaptureOutput, AVCapturePhoto,
    AVCapturePhotoCaptureDelegate, AVCapturePhotoOutput, AVCapturePhotoSettings, AVCaptureSession,
    AVCaptureSessionPresetPhoto, AVCaptureVideoDataOutput,
    AVCaptureVideoDataOutputSampleBufferDelegate, AVMediaType, AVMediaTypeVideo, AVVideoCodecKey,
    AVVideoCodecTypeJPEG,
};
#[cfg(target_os = "ios")]
use objc2_av_foundation::{
    AVCaptureAutoFocusRangeRestriction, AVCaptureDeviceTypeBuiltInDualWideCamera,
    AVCaptureDeviceTypeBuiltInTelephotoCamera, AVCaptureDeviceTypeBuiltInTripleCamera,
    AVCaptureDeviceTypeBuiltInUltraWideCamera, AVCaptureFlashMode,
    AVCapturePrimaryConstituentDeviceRestrictedSwitchingBehaviorConditions,
    AVCapturePrimaryConstituentDeviceSwitchingBehavior, AVCaptureTorchMode,
};
#[cfg(target_os = "macos")]
use objc2_av_foundation::{
    AVCaptureDeviceTypeContinuityCamera, AVCaptureDeviceTypeDeskViewCamera,
    AVCaptureDeviceTypeExternal,
};
use objc2_core_media::CMSampleBuffer;
use objc2_core_video::{
    CVBuffer, CVPixelBuffer, CVPixelBufferGetBaseAddress, CVPixelBufferGetBaseAddressOfPlane,
    CVPixelBufferGetBytesPerRow, CVPixelBufferGetBytesPerRowOfPlane, CVPixelBufferGetHeight,
    CVPixelBufferGetHeightOfPlane, CVPixelBufferGetPlaneCount, CVPixelBufferGetWidth,
    CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress,
    kCVPixelBufferPixelFormatTypeKey, kCVPixelFormatType_420YpCbCr8BiPlanarFullRange,
};
use objc2_foundation::{
    NSArray, NSDictionary, NSError, NSNumber, NSObject, NSObjectProtocol, NSString,
};

use crate::capabilities::Backend;

const PIXEL_FORMAT_32BGRA: u32 = 0x4247_5241;
const PIXEL_FORMAT_NV12_FULL: u32 = kCVPixelFormatType_420YpCbCr8BiPlanarFullRange;

static FRAME_SEQUENCE: AtomicU64 = AtomicU64::new(0);
// Whether the app wants the camera to run, which it may take back while the
// user still answers the system's question.
static CAMERA_WANTED: AtomicBool = AtomicBool::new(false);
// Whether the user's answer, or the start that follows a yes, is still to come.
static ANSWER_AWAITED: AtomicBool = AtomicBool::new(false);

fn buffer_pool() -> &'static Mutex<Vec<Vec<u8>>> {
    static POOL: OnceLock<Mutex<Vec<Vec<u8>>>> = OnceLock::new();
    POOL.get_or_init(|| Mutex::new(Vec::new()))
}

struct SessionHolder {
    session: Retained<AVCaptureSession>,
    photo_output: Option<Retained<AVCapturePhotoOutput>>,
    device: Retained<AVCaptureDevice>,
    _delegate: Retained<FrameDelegate>,
    _queue: DispatchRetained<DispatchQueue>,
}
unsafe impl Send for SessionHolder {}

fn session_slot() -> &'static Mutex<Option<SessionHolder>> {
    static SLOT: OnceLock<Mutex<Option<SessionHolder>>> = OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(None))
}

fn flash_slot() -> &'static Mutex<FlashMode> {
    static SLOT: OnceLock<Mutex<FlashMode>> = OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(FlashMode::Off))
}

#[cfg(target_os = "ios")]
struct RotationCoordinatorHolder(Retained<AnyObject>);

#[cfg(target_os = "ios")]
// SAFETY: AVCaptureDeviceRotationCoordinator properties are read under a mutex and released
// when the capture session stops.
unsafe impl Send for RotationCoordinatorHolder {}

#[cfg(target_os = "ios")]
fn rotation_coordinator_slot() -> &'static Mutex<Option<RotationCoordinatorHolder>> {
    static SLOT: OnceLock<Mutex<Option<RotationCoordinatorHolder>>> = OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(None))
}

fn lens_slot() -> &'static Mutex<Option<String>> {
    static SLOT: OnceLock<Mutex<Option<String>>> = OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(None))
}

#[doc(hidden)]
pub const CAMERA: Backend = Backend::new(|_| set_platform_camera(Arc::new(AppleCamera)));

struct AppleCamera;

impl Camera for AppleCamera {
    fn start(&self) -> Result<(), CameraError> {
        CAMERA_WANTED.store(true, Ordering::Release);
        if session_slot().lock().is_ok_and(|s| s.is_some()) {
            cranpose_services::publish_camera_state(CameraState::Running {
                device: "camera".to_string(),
            });
            return Ok(());
        }
        if ANSWER_AWAITED.load(Ordering::Acquire) {
            return Ok(());
        }
        let media_type = video_media_type()?;
        match unsafe { AVCaptureDevice::authorizationStatusForMediaType(media_type) } {
            AVAuthorizationStatus::Authorized => self.open(media_type),
            AVAuthorizationStatus::Denied | AVAuthorizationStatus::Restricted => {
                CAMERA_WANTED.store(false, Ordering::Release);
                Err(CameraError::PermissionDenied)
            }
            _ => {
                ask_for_camera(media_type);
                Ok(())
            }
        }
    }

    fn request_still(&self) -> Result<(), CameraError> {
        if session_slot().lock().map_or(true, |s| s.is_none()) {
            return Err(CameraError::NotRunning);
        }
        std::thread::Builder::new()
            .name("cranpose-camera-still".to_string())
            .spawn(|| {
                cranpose_services::publish_camera_still(capture_photo().ok_or_else(|| {
                    CameraError::Failed("the still capture produced no image".to_string())
                }));
            })
            .map_err(|error| CameraError::Failed(error.to_string()))?;
        Ok(())
    }

    #[cfg(target_os = "ios")]
    fn set_torch(&self, on: bool) -> bool {
        let Ok(slot) = session_slot().lock() else {
            return false;
        };
        let Some(holder) = slot.as_ref() else {
            return false;
        };
        let device = &holder.device;
        let mode = if on {
            AVCaptureTorchMode::On
        } else {
            AVCaptureTorchMode::Off
        };
        if !unsafe { device.hasTorch() } || !unsafe { device.isTorchModeSupported(mode) } {
            return false;
        }
        if unsafe { device.lockForConfiguration() }.is_err() {
            return false;
        }
        unsafe { device.setTorchMode(mode) };
        unsafe { device.unlockForConfiguration() };
        true
    }

    #[cfg(target_os = "macos")]
    fn set_torch(&self, _on: bool) -> bool {
        false
    }

    fn lenses(&self) -> Vec<CameraLens> {
        all_lenses()
    }

    fn lens(&self) -> Option<String> {
        if let Ok(slot) = session_slot().lock()
            && let Some(holder) = slot.as_ref()
        {
            return Some(unsafe { holder.device.uniqueID() }.to_string());
        }
        lens_slot().lock().ok().and_then(|slot| slot.clone())
    }

    fn use_lens(&self, id: &str) -> bool {
        if !all_lenses().iter().any(|lens| lens.id == id) {
            return false;
        }
        let running = session_slot().lock().is_ok_and(|s| s.is_some());
        match lens_slot().lock() {
            Ok(mut slot) => *slot = Some(id.to_string()),
            Err(_) => return false,
        }
        if !running {
            publish_lenses(Some(id.to_string()));
            return true;
        }
        self.stop();
        match self.start() {
            Ok(()) => true,
            Err(error) => {
                publish_failure(error);
                false
            }
        }
    }

    #[cfg(target_os = "ios")]
    fn has_flash(&self) -> bool {
        if let Ok(slot) = session_slot().lock()
            && let Some(holder) = slot.as_ref()
        {
            return unsafe { holder.device.hasFlash() };
        }
        back_lenses()
            .first()
            .is_some_and(|device| unsafe { device.hasFlash() })
    }

    #[cfg(target_os = "macos")]
    fn has_flash(&self) -> bool {
        false
    }

    fn set_flash(&self, mode: FlashMode) -> bool {
        match flash_slot().lock() {
            Ok(mut slot) => *slot = mode,
            Err(_) => return false,
        }
        self.has_flash()
    }

    fn stop(&self) {
        CAMERA_WANTED.store(false, Ordering::Release);
        #[cfg(target_os = "ios")]
        if let Ok(mut coord) = rotation_coordinator_slot().lock() {
            *coord = None;
        }
        if let Ok(mut slot) = session_slot().lock()
            && let Some(holder) = slot.take()
        {
            // SAFETY: holder owns a valid AVCaptureSession.
            unsafe { holder.session.stopRunning() };
        }
        FRAME_SEQUENCE.store(0, Ordering::Release);
    }
}

impl AppleCamera {
    // Opens the camera that the user allowed and tells the app, unless the app
    // stopped it meanwhile.
    fn open(&self, media_type: &AVMediaType) -> Result<(), CameraError> {
        let device = start_session(media_type)?;
        if CAMERA_WANTED.load(Ordering::Acquire) {
            cranpose_services::publish_camera_state(CameraState::Running { device });
            publish_lenses(self.lens());
        } else {
            self.stop();
        }
        Ok(())
    }
}

fn video_media_type() -> Result<&'static AVMediaType, CameraError> {
    unsafe { AVMediaTypeVideo }
        .ok_or_else(|| CameraError::Failed("AVMediaTypeVideo unavailable".into()))
}

fn publish_failure(error: CameraError) {
    cranpose_services::publish_camera_state(CameraState::Failed(error));
}

// Asks the user for the camera and opens it after a yes. The answer comes on a
// queue of the system. A session blocks while it starts, so it starts on a
// thread of its own.
fn ask_for_camera(media_type: &AVMediaType) {
    ANSWER_AWAITED.store(true, Ordering::Release);
    let answer = RcBlock::new(|granted: Bool| {
        let opening = if granted.as_bool() {
            std::thread::Builder::new()
                .name("cranpose-camera-start".to_string())
                .spawn(open_after_the_answer)
                .map(drop)
                .map_err(|error| CameraError::Failed(error.to_string()))
        } else {
            CAMERA_WANTED.store(false, Ordering::Release);
            Err(CameraError::PermissionDenied)
        };
        if let Err(error) = opening {
            ANSWER_AWAITED.store(false, Ordering::Release);
            publish_failure(error);
        }
    });
    unsafe {
        AVCaptureDevice::requestAccessForMediaType_completionHandler(media_type, &answer);
    }
}

fn open_after_the_answer() {
    let opened = if CAMERA_WANTED.load(Ordering::Acquire) {
        video_media_type().and_then(|media_type| AppleCamera.open(media_type))
    } else {
        Ok(())
    };
    ANSWER_AWAITED.store(false, Ordering::Release);
    if let Err(error) = opened {
        publish_failure(error);
    }
}

#[cfg(target_os = "ios")]
fn back_lenses() -> Vec<Retained<AVCaptureDevice>> {
    let types: [&AVCaptureDeviceType; 3] = unsafe {
        [
            AVCaptureDeviceTypeBuiltInUltraWideCamera,
            AVCaptureDeviceTypeBuiltInWideAngleCamera,
            AVCaptureDeviceTypeBuiltInTelephotoCamera,
        ]
    };
    let mut found = discover_devices(&types, AVCaptureDevicePosition::Back);
    found.sort_by_key(|device| lens_order(device));
    if let Some(automatic) = automatic_camera_types()
        .into_iter()
        .find_map(|device_type| {
            discover_devices(&[device_type], AVCaptureDevicePosition::Back)
                .into_iter()
                .next()
        })
    {
        found.push(automatic);
    }
    found
}

#[cfg(target_os = "ios")]
fn front_lenses() -> Vec<Retained<AVCaptureDevice>> {
    let types: [&AVCaptureDeviceType; 1] = unsafe { [AVCaptureDeviceTypeBuiltInWideAngleCamera] };
    discover_devices(&types, AVCaptureDevicePosition::Front)
}

#[cfg(target_os = "macos")]
fn mac_devices() -> Vec<Retained<AVCaptureDevice>> {
    let types: [&AVCaptureDeviceType; 4] = unsafe {
        [
            AVCaptureDeviceTypeBuiltInWideAngleCamera,
            AVCaptureDeviceTypeExternal,
            AVCaptureDeviceTypeContinuityCamera,
            AVCaptureDeviceTypeDeskViewCamera,
        ]
    };
    discover_devices(&types, AVCaptureDevicePosition::Unspecified)
}

fn discover_devices(
    types: &[&AVCaptureDeviceType],
    position: AVCaptureDevicePosition,
) -> Vec<Retained<AVCaptureDevice>> {
    let Some(media_type) = (unsafe { AVMediaTypeVideo }) else {
        return Vec::new();
    };
    let wanted = NSArray::from_slice(types);
    let session = unsafe {
        AVCaptureDeviceDiscoverySession::discoverySessionWithDeviceTypes_mediaType_position(
            &wanted,
            Some(media_type),
            position,
        )
    };
    unsafe { session.devices() }.to_vec()
}

#[cfg(target_os = "ios")]
fn all_lenses() -> Vec<CameraLens> {
    let mut lenses: Vec<CameraLens> = back_lenses()
        .into_iter()
        .map(|device| CameraLens {
            id: unsafe { device.uniqueID() }.to_string(),
            name: lens_name(&device),
            facing: LensFacing::Back,
        })
        .collect();
    for (index, device) in front_lenses().into_iter().enumerate() {
        lenses.push(CameraLens {
            id: unsafe { device.uniqueID() }.to_string(),
            name: if index == 0 {
                "Front".to_string()
            } else {
                format!("Front {}", index + 1)
            },
            facing: LensFacing::Front,
        });
    }
    lenses
}

#[cfg(target_os = "macos")]
fn all_lenses() -> Vec<CameraLens> {
    mac_devices()
        .into_iter()
        .map(|device| CameraLens {
            id: unsafe { device.uniqueID() }.to_string(),
            name: unsafe { device.localizedName() }.to_string(),
            facing: match unsafe { device.position() } {
                AVCaptureDevicePosition::Front => LensFacing::Front,
                AVCaptureDevicePosition::Back => LensFacing::Back,
                _ => LensFacing::External,
            },
        })
        .collect()
}

fn publish_lenses(active: Option<String>) {
    publish_camera_lenses(CameraLenses {
        lenses: all_lenses(),
        active,
    });
}

#[cfg(target_os = "ios")]
fn lens_order(device: &AVCaptureDevice) -> u8 {
    let kind = unsafe { device.deviceType() };
    let ultra = unsafe { AVCaptureDeviceTypeBuiltInUltraWideCamera };
    let wide = unsafe { AVCaptureDeviceTypeBuiltInWideAngleCamera };
    if automatic_camera_types().contains(&&*kind) {
        3
    } else if &*kind == ultra {
        0
    } else if &*kind == wide {
        1
    } else {
        2
    }
}

#[cfg(target_os = "ios")]
fn lens_name(device: &AVCaptureDevice) -> String {
    match lens_order(device) {
        0 => "Ultra wide".into(),
        1 => "Wide".into(),
        3 => "Automatic".into(),
        _ => "Tele".into(),
    }
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "CranposeCameraDelegate"]
    #[ivars = ()]
    struct FrameDelegate;

    unsafe impl NSObjectProtocol for FrameDelegate {}

    unsafe impl AVCaptureVideoDataOutputSampleBufferDelegate for FrameDelegate {
        #[unsafe(method(captureOutput:didOutputSampleBuffer:fromConnection:))]
        unsafe fn did_output(
            &self,
            _output: &AVCaptureOutput,
            sample_buffer: &CMSampleBuffer,
            connection: &AVCaptureConnection,
        ) {
            if let Some(frame) = frame_from_sample(sample_buffer, connection) {
                if let Some(old) = cranpose_services::latest_camera_frame()
                    && let Ok(mut pool) = buffer_pool().lock()
                    && pool.len() < 3
                {
                    pool.push(old.bytes);
                }
                cranpose_services::publish_camera_frame(frame);
            }
        }
    }
);

impl FrameDelegate {
    fn new() -> Retained<Self> {
        let this = Self::alloc().set_ivars(());
        unsafe { msg_send![super(this), init] }
    }
}

type PhotoSender = mpsc::Sender<Option<Vec<u8>>>;

fn photo_result_slot() -> &'static Mutex<Option<PhotoSender>> {
    static SLOT: OnceLock<Mutex<Option<PhotoSender>>> = OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(None))
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "CranposePhotoDelegate"]
    #[ivars = ()]
    struct PhotoDelegate;

    unsafe impl NSObjectProtocol for PhotoDelegate {}

    unsafe impl AVCapturePhotoCaptureDelegate for PhotoDelegate {
        #[unsafe(method(captureOutput:didFinishProcessingPhoto:error:))]
        unsafe fn did_finish_photo(
            &self,
            _output: &AVCapturePhotoOutput,
            photo: &AVCapturePhoto,
            error: Option<&NSError>,
        ) {
            let jpeg = if error.is_some() {
                None
            } else {
                unsafe { photo.fileDataRepresentation() }.map(|data| data.to_vec())
            };
            if let Ok(mut slot) = photo_result_slot().lock()
                && let Some(sender) = slot.take()
            {
                let _ = sender.send(jpeg);
            }
        }
    }
);

impl PhotoDelegate {
    fn new() -> Retained<Self> {
        let this = Self::alloc().set_ivars(());
        unsafe { msg_send![super(this), init] }
    }
}

fn capture_photo() -> Option<CameraStill> {
    static CAPTURE_GATE: Mutex<()> = Mutex::new(());
    let _gate = CAPTURE_GATE.lock().ok()?;

    let (sender, receiver) = mpsc::channel::<Option<Vec<u8>>>();
    let delegate = PhotoDelegate::new();
    {
        let slot = session_slot().lock().ok()?;
        let holder = slot.as_ref()?;
        let photo_output = holder.photo_output.as_ref()?;
        if let Ok(mut result) = photo_result_slot().lock() {
            *result = Some(sender);
        }
        let codec_key: &NSString = unsafe { AVVideoCodecKey }?;
        let codec_value: &NSString = unsafe { AVVideoCodecTypeJPEG }?;
        let codec: &AnyObject = codec_value.as_ref();
        let format = NSDictionary::from_slices(&[codec_key], &[codec]);
        let settings = unsafe { AVCapturePhotoSettings::photoSettingsWithFormat(Some(&format)) };
        #[cfg(target_os = "ios")]
        {
            #[expect(deprecated, reason = "the replacement needs iOS 16")]
            unsafe {
                settings.setHighResolutionPhotoEnabled(true);
            }
            let wanted = match *flash_slot().lock().ok()? {
                FlashMode::Off => AVCaptureFlashMode::Off,
                FlashMode::Auto => AVCaptureFlashMode::Auto,
                FlashMode::On => AVCaptureFlashMode::On,
            };
            let supported = unsafe { photo_output.supportedFlashModes() }
                .iter()
                .any(|mode| mode.as_i64() == wanted.0 as i64);
            if supported {
                unsafe { settings.setFlashMode(wanted) };
            }
        }
        unsafe {
            photo_output
                .capturePhotoWithSettings_delegate(&settings, ProtocolObject::from_ref(&*delegate));
        }
    }

    let jpeg = receiver.recv_timeout(Duration::from_secs(5)).ok().flatten();
    if jpeg.is_none()
        && let Ok(mut result) = photo_result_slot().lock()
    {
        *result = None;
    }
    drop(delegate);
    jpeg.map(|jpeg| CameraStill { jpeg })
}

#[cfg(target_os = "ios")]
fn install_rotation_coordinator(device: &AVCaptureDevice) {
    let coordinator = AnyClass::get(c"AVCaptureDeviceRotationCoordinator").and_then(|cls| {
        // SAFETY: AVCaptureDeviceRotationCoordinator exists on iOS 17+ and accepts a valid
        // AVCaptureDevice with a nil previewLayer for gravity-based horizon-level capture angles.
        unsafe {
            let allocated: *mut AnyObject = msg_send![cls, alloc];
            if allocated.is_null() {
                return None;
            }
            let nil_layer: *const AnyObject = std::ptr::null();
            let raw: *mut AnyObject =
                msg_send![allocated, initWithDevice: device, previewLayer: nil_layer];
            Retained::from_raw(raw).map(RotationCoordinatorHolder)
        }
    });
    if let Ok(mut slot) = rotation_coordinator_slot().lock() {
        *slot = coordinator;
    }
}

#[cfg(target_os = "ios")]
fn sample_rotation_degrees(connection: &AVCaptureConnection) -> u16 {
    let desired_angle = rotation_coordinator_slot()
        .lock()
        .ok()
        .and_then(|slot| {
            slot.as_ref().map(|holder| {
                // SAFETY: holder wraps a valid AVCaptureDeviceRotationCoordinator instance.
                let angle: f64 =
                    unsafe { msg_send![&*holder.0, videoRotationAngleForHorizonLevelCapture] };
                angle
            })
        })
        .unwrap_or(90.0);
    // SAFETY: checks selector availability before calling iOS 17+ videoRotationAngle getter.
    let applied_angle = unsafe {
        if connection.respondsToSelector(sel!(videoRotationAngle)) {
            let angle: f64 = msg_send![connection, videoRotationAngle];
            angle
        } else {
            0.0
        }
    };
    let delta = ((desired_angle - applied_angle).round() as i32).rem_euclid(360);
    (((delta + 45) / 90) * 90 % 360) as u16
}

#[cfg(target_os = "macos")]
fn sample_rotation_degrees(_connection: &AVCaptureConnection) -> u16 {
    0
}

fn copy_nv12_planes(pixel_buffer: &CVPixelBuffer, width: usize, height: usize, out: &mut Vec<u8>) {
    let y_len = width * height;
    let uv_rows = height / 2;
    let uv_len = width * uv_rows;
    out.clear();
    out.resize(y_len + uv_len, 128);

    let y_base = CVPixelBufferGetBaseAddressOfPlane(pixel_buffer, 0).cast::<u8>();
    let y_stride = CVPixelBufferGetBytesPerRowOfPlane(pixel_buffer, 0);
    let y_plane_h = CVPixelBufferGetHeightOfPlane(pixel_buffer, 0).min(height);
    if !y_base.is_null() && y_stride >= width {
        for y in 0..y_plane_h {
            // SAFETY: pixel_buffer is locked for ReadOnly and row lies within plane 0 bounds.
            let src = unsafe { slice::from_raw_parts(y_base.add(y * y_stride), width) };
            out[y * width..(y + 1) * width].copy_from_slice(src);
        }
    }

    let uv_base = CVPixelBufferGetBaseAddressOfPlane(pixel_buffer, 1).cast::<u8>();
    let uv_stride = CVPixelBufferGetBytesPerRowOfPlane(pixel_buffer, 1);
    let uv_plane_h = CVPixelBufferGetHeightOfPlane(pixel_buffer, 1).min(uv_rows);
    if !uv_base.is_null() && uv_stride >= width {
        for y in 0..uv_plane_h {
            // SAFETY: pixel_buffer is locked for ReadOnly and row lies within plane 1 bounds.
            let src = unsafe { slice::from_raw_parts(uv_base.add(y * uv_stride), width) };
            let dst_off = y_len + y * width;
            out[dst_off..dst_off + width].copy_from_slice(src);
        }
    }
}

fn frame_from_sample(
    sample: &CMSampleBuffer,
    connection: &AVCaptureConnection,
) -> Option<CameraFrame> {
    // SAFETY: sample is a valid CMSampleBuffer from AVFoundation's capture delegate callback.
    let image_buffer = unsafe { sample.image_buffer() }?;
    // SAFETY: CVPixelBuffer is a CoreVideo subtype of CVImageBuffer/CVBuffer.
    let pixel_buffer: &CVPixelBuffer =
        unsafe { &*((&*image_buffer as *const CVBuffer) as *const CVPixelBuffer) };

    let flags = CVPixelBufferLockFlags::ReadOnly;
    // SAFETY: pairs with CVPixelBufferUnlockBaseAddress before returning.
    unsafe { CVPixelBufferLockBaseAddress(pixel_buffer, flags) };

    let width = CVPixelBufferGetWidth(pixel_buffer);
    let height = CVPixelBufferGetHeight(pixel_buffer);
    let plane_count = CVPixelBufferGetPlaneCount(pixel_buffer);

    let mut bytes = buffer_pool()
        .lock()
        .ok()
        .and_then(|mut pool| pool.pop())
        .unwrap_or_default();

    let format = if plane_count == 2 && width.is_multiple_of(2) && height.is_multiple_of(2) {
        copy_nv12_planes(pixel_buffer, width, height, &mut bytes);
        FrameFormat::Nv12
    } else {
        let bytes_per_row = CVPixelBufferGetBytesPerRow(pixel_buffer);
        let base = CVPixelBufferGetBaseAddress(pixel_buffer) as *const u8;
        bytes.clear();
        bytes.resize(width * height * 4, 0);
        if !base.is_null() && bytes_per_row >= width * 4 {
            for y in 0..height {
                // SAFETY: pixel_buffer is locked ReadOnly and y * bytes_per_row + width * 4 is in bounds.
                let src_row = unsafe { base.add(y * bytes_per_row) };
                let out_row = &mut bytes[y * width * 4..(y + 1) * width * 4];
                for x in 0..width {
                    // SAFETY: x < width and bytes_per_row >= width * 4.
                    let (b, g, r, a) = unsafe {
                        let src = src_row.add(x * 4);
                        (*src, *src.add(1), *src.add(2), *src.add(3))
                    };
                    let dst = x * 4;
                    out_row[dst] = r;
                    out_row[dst + 1] = g;
                    out_row[dst + 2] = b;
                    out_row[dst + 3] = a;
                }
            }
        }
        FrameFormat::Rgba8
    };

    // SAFETY: matches the CVPixelBufferLockBaseAddress call above.
    unsafe { CVPixelBufferUnlockBaseAddress(pixel_buffer, flags) };

    let rotation = sample_rotation_degrees(connection);
    CameraFrame::new(
        width as u32,
        height as u32,
        format,
        rotation,
        FRAME_SEQUENCE.fetch_add(1, Ordering::AcqRel),
        bytes,
    )
}

#[cfg(target_os = "ios")]
fn automatic_camera_types() -> [&'static AVCaptureDeviceType; 2] {
    unsafe {
        [
            AVCaptureDeviceTypeBuiltInTripleCamera,
            AVCaptureDeviceTypeBuiltInDualWideCamera,
        ]
    }
}

fn select_camera_device(media_type: &AVMediaType) -> Option<Retained<AVCaptureDevice>> {
    if let Some(id) = lens_slot().lock().ok().and_then(|slot| slot.clone()) {
        let wanted = NSString::from_str(&id);
        if let Some(device) = unsafe { AVCaptureDevice::deviceWithUniqueID(&wanted) } {
            return Some(device);
        }
    }
    #[cfg(target_os = "ios")]
    {
        for device_type in automatic_camera_types() {
            if let Some(device) = unsafe {
                AVCaptureDevice::defaultDeviceWithDeviceType_mediaType_position(
                    device_type,
                    Some(media_type),
                    AVCaptureDevicePosition::Back,
                )
            } {
                return Some(device);
            }
        }
    }
    unsafe { AVCaptureDevice::defaultDeviceWithMediaType(media_type) }
}

fn start_session(media_type: &AVMediaType) -> Result<String, CameraError> {
    let device = select_camera_device(media_type).ok_or(CameraError::Unsupported)?;
    let name = unsafe { device.localizedName() }.to_string();

    if unsafe { device.lockForConfiguration() }.is_ok() {
        #[cfg(target_os = "ios")]
        {
            if unsafe { device.isAutoFocusRangeRestrictionSupported() } {
                unsafe {
                    device.setAutoFocusRangeRestriction(AVCaptureAutoFocusRangeRestriction::Near);
                };
            }
            if unsafe { device.primaryConstituentDeviceSwitchingBehavior() }
                != AVCapturePrimaryConstituentDeviceSwitchingBehavior::Unsupported
            {
                unsafe {
                    device.setPrimaryConstituentDeviceSwitchingBehavior_restrictedSwitchingBehaviorConditions(
                        AVCapturePrimaryConstituentDeviceSwitchingBehavior::Auto,
                        AVCapturePrimaryConstituentDeviceRestrictedSwitchingBehaviorConditions(0),
                    );
                };
            }
        }
        if unsafe { device.isFocusModeSupported(AVCaptureFocusMode::ContinuousAutoFocus) } {
            unsafe { device.setFocusMode(AVCaptureFocusMode::ContinuousAutoFocus) };
        }
        unsafe { device.unlockForConfiguration() };
    }

    let input = unsafe { AVCaptureDeviceInput::deviceInputWithDevice_error(&device) }
        .map_err(|_| CameraError::Failed("could not open camera input".into()))?;

    let session = unsafe { AVCaptureSession::new() };
    unsafe { session.beginConfiguration() };
    let preset = unsafe { AVCaptureSessionPresetPhoto };
    if unsafe { session.canSetSessionPreset(preset) } {
        unsafe { session.setSessionPreset(preset) };
    }
    if !unsafe { session.canAddInput(&input) } {
        return Err(CameraError::Failed("cannot add camera input".into()));
    }
    unsafe { session.addInput(&input) };

    let output = unsafe { AVCaptureVideoDataOutput::new() };
    // Prefer native NV12 (420f) to avoid 4-byte BGRA->RGBA CPU swizzling and feed hardware
    // encoders directly; fall back to 32BGRA for external webcams that omit NV12.
    // SAFETY: queries supported pixel formats from a valid AVCaptureVideoDataOutput.
    let supports_nv12 = unsafe { output.availableVideoCVPixelFormatTypes() }
        .iter()
        .any(|fmt| fmt.unsignedIntValue() == PIXEL_FORMAT_NV12_FULL);
    let chosen_pixel_format = if supports_nv12 {
        PIXEL_FORMAT_NV12_FULL
    } else {
        PIXEL_FORMAT_32BGRA
    };
    // SAFETY: CoreVideo pixel format key is a toll-free bridged CFString/NSString constant.
    let key: &NSString =
        unsafe { &*(kCVPixelBufferPixelFormatTypeKey as *const _ as *const NSString) };
    let value = NSNumber::numberWithUnsignedInt(chosen_pixel_format);
    let value_obj: &AnyObject = &value;
    let settings = NSDictionary::from_slices(&[key], &[value_obj]);
    // SAFETY: settings dictionary contains the documented pixel format key and NSNumber value.
    unsafe { output.setVideoSettings(Some(&settings)) };
    // SAFETY: valid AVCaptureVideoDataOutput method.
    unsafe { output.setAlwaysDiscardsLateVideoFrames(true) };

    let delegate = FrameDelegate::new();
    let queue = DispatchQueue::new("com.cranpose.camera", None);
    unsafe {
        output.setSampleBufferDelegate_queue(
            Some(ProtocolObject::from_ref(&*delegate)),
            Some(&queue),
        );
    };
    if !unsafe { session.canAddOutput(&output) } {
        return Err(CameraError::Failed("cannot add camera output".into()));
    }
    unsafe { session.addOutput(&output) };

    // A camera without this output still shows its frames and takes no still.
    let candidate_photo = unsafe { AVCapturePhotoOutput::new() };
    let photo_output = if unsafe { session.canAddOutput(&candidate_photo) } {
        unsafe { session.addOutput(&candidate_photo) };
        #[cfg(target_os = "ios")]
        #[expect(deprecated, reason = "the replacement needs iOS 16")]
        unsafe {
            candidate_photo.setHighResolutionCaptureEnabled(true);
        }
        Some(candidate_photo)
    } else {
        None
    };

    #[cfg(target_os = "ios")]
    install_rotation_coordinator(&device);

    // SAFETY: commits capture session configuration and starts running on a background thread.
    unsafe { session.commitConfiguration() };
    // SAFETY: valid AVCaptureSession.
    unsafe { session.startRunning() };

    if let Ok(mut slot) = session_slot().lock() {
        *slot = Some(SessionHolder {
            session,
            photo_output,
            device,
            _delegate: delegate,
            _queue: queue,
        });
    }
    Ok(name)
}
