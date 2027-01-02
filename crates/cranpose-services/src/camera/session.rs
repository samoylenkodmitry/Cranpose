use std::sync::{Arc, atomic::Ordering};

use portable_atomic::AtomicBool;

use super::{
    CameraError, CameraRef, CameraState, LensFacing, camera, camera_lenses, camera_state,
    publish_camera_state,
};

static RESERVED: AtomicBool = AtomicBool::new(false);

// Platform operations can synchronously notify observers. A competing request must
// return immediately, even when it originates inside the opening or closing callback.
struct Reservation;

impl Reservation {
    fn take() -> Result<Self, CameraError> {
        RESERVED
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .map(|_| Self)
            .map_err(|_| busy())
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        RESERVED.store(false, Ordering::Release);
    }
}

fn busy() -> CameraError {
    CameraError::Failed("The camera is already in use.".into())
}

/// Exclusive control of camera start and stop until this value drops.
///
/// Keep the session with the screen or call that uses the camera. Other consumers
/// can still observe frames. Only the owner should subscribe to them during capture.
#[must_use = "dropping the session stops the camera"]
pub struct CameraSession {
    camera: CameraRef,
    _reservation: Reservation,
}

impl CameraSession {
    /// Opens an idle camera. A busy request leaves the current state and lens alone.
    /// A preferred facing selects an initial lens only if the device has none selected.
    /// Observe [`CameraState`] for asynchronous startup, errors and interruptions.
    pub fn open(preferred_facing: Option<LensFacing>) -> Result<Self, CameraError> {
        let reservation = Reservation::take()?;
        if camera_state().is_active() {
            return Err(busy());
        }
        let camera = backend()?;
        if let Some(facing) = preferred_facing
            && camera.lens().is_none()
        {
            let devices = camera.lenses();
            let lenses = if devices.is_empty() {
                camera_lenses().lenses
            } else {
                devices
            };
            if let Some(lens) = lenses.iter().find(|lens| lens.facing == facing) {
                // Where the switch fails, the camera's own lens stays.
                let _: bool = camera.use_lens(&lens.id);
            }
        }
        start(&camera)?;
        Ok(Self {
            camera,
            _reservation: reservation,
        })
    }
}

impl Drop for CameraSession {
    fn drop(&mut self) {
        self.camera.stop();
        if camera().is_some_and(|current| Arc::ptr_eq(&current, &self.camera)) {
            publish_camera_state(CameraState::Stopped);
        }
    }
}

fn backend() -> Result<CameraRef, CameraError> {
    camera().ok_or_else(|| {
        publish_camera_state(CameraState::Failed(CameraError::Unsupported));
        CameraError::Unsupported
    })
}

fn start(device: &CameraRef) -> Result<(), CameraError> {
    publish_camera_state(CameraState::Starting);
    device.start().inspect_err(|error| {
        publish_camera_state(CameraState::Failed(error.clone()));
    })
}

/// Starts an unscoped camera. An existing [`CameraSession`] rejects the request.
/// The camera publishes [`CameraState::Starting`] before it opens.
pub fn start_camera() -> Result<(), CameraError> {
    let _reservation = Reservation::take()?;
    start(&backend()?)
}

/// Stops an unscoped camera. A [`CameraSession`] keeps its device until drop.
pub fn stop_camera() {
    let Ok(_reservation) = Reservation::take() else {
        return;
    };
    if let Some(camera) = camera() {
        camera.stop();
    }
    publish_camera_state(CameraState::Stopped);
}
