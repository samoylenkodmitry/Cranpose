use std::sync::Arc;

use cranpose_services::{
    Camera, CameraError, CameraFrame, CameraSession, CameraState, FrameFormat, camera_state,
    clear_platform_camera, latest_camera_frame, publish_camera_frame, publish_camera_state,
    set_platform_camera, start_camera, stop_camera,
};

struct Capture;

impl Camera for Capture {
    fn start(&self) -> Result<(), CameraError> {
        publish_camera_state(CameraState::Running {
            device: "front".into(),
        });
        Ok(())
    }

    fn stop(&self) {
        publish_camera_state(CameraState::Stopped);
    }
}

#[test]
fn a_late_preview_cleanup_cannot_stop_a_call_or_supply_its_first_frame() {
    let _registry = crate::capability_state_integration::one_registry_at_a_time();
    set_platform_camera(Arc::new(Capture));
    let preview = CameraSession::open(None).expect("preview");
    publish_camera_frame(
        CameraFrame::new(2, 2, FrameFormat::Rgb8, 0, 4, vec![1; 12]).expect("picture"),
    );
    assert!(latest_camera_frame().is_some());
    assert!(CameraSession::open(None).is_err());
    assert!(camera_state().is_running());
    drop(preview);
    assert_eq!(camera_state(), CameraState::Stopped);
    assert!(latest_camera_frame().is_none());

    let call = CameraSession::open(None).expect("call");
    stop_camera();
    assert!(start_camera().is_err());
    assert!(camera_state().is_running());
    assert!(latest_camera_frame().is_none());
    drop(call);

    start_camera().expect("unscoped preview");
    assert!(CameraSession::open(None).is_err());
    stop_camera();
    clear_platform_camera();
    assert!(matches!(
        CameraSession::open(None),
        Err(CameraError::Unsupported)
    ));
    set_platform_camera(Arc::new(Capture));
    let recovered = CameraSession::open(None).expect("retry after failure");
    drop(recovered);
    clear_platform_camera();
}
