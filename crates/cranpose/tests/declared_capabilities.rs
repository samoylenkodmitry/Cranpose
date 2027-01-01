use cranpose::{
    AppLauncher,
    capabilities::{AppCapabilities, Capabilities, Service, Use, backend},
};

// The constant that the generated source names for each service. The match is
// exhaustive, so a new service does not compile without one.
macro_rules! constants {
    ($($service:ident $constant:ident),+ $(,)?) => {
        const SERVICES: &[Service] = &[$(Service::$service),+];

        fn constant(service: Service) -> &'static str {
            match service {
                $(Service::$service => {
                    let _ = backend::$constant;
                    stringify!($constant)
                })+
            }
        }
    };
}

constants!(
    Anchors ANCHORS,
    Background BACKGROUND,
    Billing BILLING,
    BodyTracking BODY_TRACKING,
    CallUi CALL_UI,
    Camera CAMERA,
    Contacts CONTACTS,
    ControllerModels CONTROLLER_MODELS,
    DeviceAuth DEVICE_AUTH,
    DeviceMotion DEVICE_MOTION,
    EyeTracking EYE_TRACKING,
    FaceTracking FACE_TRACKING,
    HandTracking HAND_TRACKING,
    Haptics HAPTICS,
    HeartRate HEART_RATE,
    Location LOCATION,
    Media MEDIA,
    MediaCaptures MEDIA_CAPTURES,
    Microphone MICROPHONE,
    MicrophoneStandby MICROPHONE_STANDBY,
    Network NETWORK,
    NetworkRequest NETWORK_REQUEST,
    Notifications NOTIFICATIONS,
    Overlay OVERLAY,
    Passkeys PASSKEYS,
    PhotoLibrary PHOTO_LIBRARY,
    PhotoLibraryAdd PHOTO_LIBRARY_ADD,
    PictureInPicture PICTURE_IN_PICTURE,
    PlaneTracking PLANE_TRACKING,
    ScreenCapture SCREEN_CAPTURE,
    SpeechRecognition SPEECH_RECOGNITION,
    Update UPDATE,
    Wearable WEARABLE,
);

#[test]
fn the_generated_source_can_name_the_code_of_every_service() {
    for service in SERVICES {
        let generated = service.name().replace('-', "_").to_uppercase();
        assert_eq!(generated, constant(*service));
    }
}

#[test]
fn the_launcher_keeps_what_the_application_declared() {
    const DECLARED: AppCapabilities = AppCapabilities::new(
        Capabilities {
            uses: &[Use::camera("Reads a receipt.")],
            ..Capabilities::NONE
        },
        &[backend::CAMERA],
    );
    let launcher = AppLauncher::new().with_capabilities(&DECLARED);
    let kept = launcher.capabilities();
    assert!(kept.has(Service::Camera));
    assert_eq!(kept.reason_for(Service::Camera), Some("Reads a receipt."));
    assert!(!kept.has(Service::Microphone));
    assert!(!AppLauncher::new().capabilities().has(Service::Camera));
}

#[test]
fn native_packages_can_register_runtime_links_without_losing_camera_access() {
    const PACKAGE: AppCapabilities = AppCapabilities::new(
        Capabilities {
            uses: &[Use::camera("Scan a code.")],
            ..Capabilities::NONE
        },
        &[backend::CAMERA],
    );
    let launcher = AppLauncher::new()
        .with_application_id("org.example.scanner")
        .with_capabilities(&PACKAGE.linking(&["scan", "scan-v2"]));
    assert_eq!(launcher.capabilities().links, &["scan", "scan-v2"]);
    assert_eq!(
        launcher.capabilities().reason_for(Service::Camera),
        Some("Scan a code.")
    );
    assert!(PACKAGE.links.is_empty());
}
