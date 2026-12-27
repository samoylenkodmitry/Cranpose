#![expect(unsafe_code, reason = "Objective-C messages to Apple frameworks")]

use std::{
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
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
    CVBuffer, CVPixelBuffer, CVPixelBufferGetBaseAddress, CVPixelBufferGetBytesPerRow,
    CVPixelBufferGetHeight, CVPixelBufferGetWidth, CVPixelBufferLockBaseAddress,
    CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress, kCVPixelBufferPixelFormatTypeKey,
};
use objc2_foundation::{
    NSArray, NSDictionary, NSError, NSNumber, NSObject, NSObjectProtocol, NSString,
};

use crate::capabilities::Backend;

const PIXEL_FORMAT_32BGRA: u32 = 0x4247_5241;

static FRAME_SEQUENCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static CAMERA_WANTED: AtomicBool = AtomicBool::new(false);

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
        let media_type = unsafe { AVMediaTypeVideo }
            .ok_or_else(|| CameraError::Failed("AVMediaTypeVideo unavailable".into()))?;
        match unsafe { AVCaptureDevice::authorizationStatusForMediaType(media_type) } {
            AVAuthorizationStatus::Authorized => {
                let device = start_session_authorized(media_type)?;
                cranpose_services::publish_camera_state(CameraState::Running { device });
                publish_lenses(self.lens());
                Ok(())
            }
            AVAuthorizationStatus::Denied | AVAuthorizationStatus::Restricted => {
                CAMERA_WANTED.store(false, Ordering::Release);
                Err(CameraError::PermissionDenied)
            }
            _ => {
                let handler = RcBlock::new(|granted: Bool| {
                    if !granted.as_bool() {
                        CAMERA_WANTED.store(false, Ordering::Release);
                        cranpose_services::publish_camera_state(CameraState::Failed(
                            CameraError::PermissionDenied,
                        ));
                        return;
                    }
                    if !CAMERA_WANTED.load(Ordering::Acquire) {
                        return;
                    }
                    let _ = std::thread::Builder::new()
                        .name("cranpose-camera-start".to_string())
                        .spawn(|| {
                            if !CAMERA_WANTED.load(Ordering::Acquire) {
                                return;
                            }
                            let Some(media_type) = (unsafe { AVMediaTypeVideo }) else {
                                cranpose_services::publish_camera_state(CameraState::Failed(
                                    CameraError::Failed("AVMediaTypeVideo unavailable".into()),
                                ));
                                return;
                            };
                            match start_session_authorized(media_type) {
                                Ok(device) => {
                                    if !CAMERA_WANTED.load(Ordering::Acquire) {
                                        AppleCamera.stop();
                                        return;
                                    }
                                    cranpose_services::publish_camera_state(CameraState::Running {
                                        device,
                                    });
                                    publish_lenses(AppleCamera.lens());
                                }
                                Err(error) => {
                                    cranpose_services::publish_camera_state(CameraState::Failed(
                                        error,
                                    ));
                                }
                            }
                        });
                });
                unsafe {
                    AVCaptureDevice::requestAccessForMediaType_completionHandler(
                        media_type, &handler,
                    )
                };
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
        CAMERA_WANTED.store(true, Ordering::Release);
        match start_session() {
            Ok(device) => {
                cranpose_services::publish_camera_state(CameraState::Running { device });
                publish_lenses(Some(id.to_string()));
                true
            }
            Err(error) => {
                cranpose_services::publish_camera_state(CameraState::Failed(error));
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
        if let Ok(mut slot) = session_slot().lock()
            && let Some(holder) = slot.take()
        {
            unsafe { holder.session.stopRunning() };
        }
        FRAME_SEQUENCE.store(0, std::sync::atomic::Ordering::Release);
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
            _connection: &AVCaptureConnection,
        ) {
            if let Some(frame) = frame_from_sample(sample_buffer) {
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

fn frame_from_sample(sample: &CMSampleBuffer) -> Option<CameraFrame> {
    let image_buffer = unsafe { sample.image_buffer() }?;
    let pixel_buffer: &CVPixelBuffer =
        unsafe { &*((&*image_buffer as *const CVBuffer) as *const CVPixelBuffer) };

    let flags = CVPixelBufferLockFlags::ReadOnly;
    unsafe { CVPixelBufferLockBaseAddress(pixel_buffer, flags) };

    let width = CVPixelBufferGetWidth(pixel_buffer);
    let height = CVPixelBufferGetHeight(pixel_buffer);
    let bytes_per_row = CVPixelBufferGetBytesPerRow(pixel_buffer);
    let base = CVPixelBufferGetBaseAddress(pixel_buffer) as *const u8;

    let mut rgba = buffer_pool()
        .lock()
        .ok()
        .and_then(|mut pool| pool.pop())
        .unwrap_or_default();
    rgba.clear();
    rgba.resize(width * height * 4, 0);
    if !base.is_null() && bytes_per_row >= width * 4 {
        for y in 0..height {
            let src_row = unsafe { base.add(y * bytes_per_row) };
            let out_row = &mut rgba[y * width * 4..(y + 1) * width * 4];
            for x in 0..width {
                let src = unsafe { src_row.add(x * 4) };
                let (b, g, r, a) = unsafe { (*src, *src.add(1), *src.add(2), *src.add(3)) };
                let dst = x * 4;
                out_row[dst] = r;
                out_row[dst + 1] = g;
                out_row[dst + 2] = b;
                out_row[dst + 3] = a;
            }
        }
    }

    unsafe { CVPixelBufferUnlockBaseAddress(pixel_buffer, flags) };

    #[cfg(target_os = "ios")]
    let rotation = 90;
    #[cfg(target_os = "macos")]
    let rotation = 0;
    CameraFrame::new(
        width as u32,
        height as u32,
        FrameFormat::Rgba8,
        rotation,
        FRAME_SEQUENCE.fetch_add(1, std::sync::atomic::Ordering::AcqRel),
        rgba,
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

fn start_session() -> Result<String, CameraError> {
    let media_type = unsafe { AVMediaTypeVideo }
        .ok_or_else(|| CameraError::Failed("AVMediaTypeVideo unavailable".into()))?;
    match unsafe { AVCaptureDevice::authorizationStatusForMediaType(media_type) } {
        AVAuthorizationStatus::Authorized => start_session_authorized(media_type),
        AVAuthorizationStatus::Denied | AVAuthorizationStatus::Restricted => {
            Err(CameraError::PermissionDenied)
        }
        _ => Err(CameraError::Failed(
            "camera authorization is still pending".into(),
        )),
    }
}

fn start_session_authorized(media_type: &AVMediaType) -> Result<String, CameraError> {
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
    let key: &NSString =
        unsafe { &*(kCVPixelBufferPixelFormatTypeKey as *const _ as *const NSString) };
    let value = NSNumber::numberWithUnsignedInt(PIXEL_FORMAT_32BGRA);
    let value_obj: &AnyObject = &value;
    let settings = NSDictionary::from_slices(&[key], &[value_obj]);
    unsafe { output.setVideoSettings(Some(&settings)) };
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

    unsafe { session.commitConfiguration() };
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
