//! The services that capture media or read the device's media library.

use crate::Service;

// What a media or capture service asks of an Android device.
pub(crate) struct CaptureUse {
    pub(crate) name: &'static str,
    pub(crate) permissions: &'static [&'static str],
    pub(crate) permissions_up_to: &'static [(&'static str, u32)],
}

const CAMERA: CaptureUse = CaptureUse {
    name: "camera",
    permissions: &["android.permission.CAMERA"],
    permissions_up_to: &[],
};

const PHOTO_LIBRARY: CaptureUse = CaptureUse {
    name: "photo-library",
    permissions: &[],
    permissions_up_to: &[],
};

const PHOTO_LIBRARY_ADD: CaptureUse = CaptureUse {
    name: "photo-library-add",
    permissions: &[],
    permissions_up_to: &[],
};

const SCREEN_CAPTURE: CaptureUse = CaptureUse {
    name: "screen-capture",
    permissions: &[
        "android.permission.FOREGROUND_SERVICE",
        "android.permission.FOREGROUND_SERVICE_MEDIA_PROJECTION",
    ],
    permissions_up_to: &[],
};

const MEDIA_CAPTURES: CaptureUse = CaptureUse {
    name: "media-captures",
    permissions: &[
        "android.permission.READ_MEDIA_IMAGES",
        "android.permission.READ_MEDIA_VIDEO",
    ],
    permissions_up_to: &[("android.permission.READ_EXTERNAL_STORAGE", 32)],
};

const SPEECH_RECOGNITION: CaptureUse = CaptureUse {
    name: "speech-recognition",
    permissions: &["android.permission.RECORD_AUDIO"],
    permissions_up_to: &[],
};

pub(crate) const fn of(service: Service) -> &'static CaptureUse {
    match service {
        Service::Camera => &CAMERA,
        Service::PhotoLibrary => &PHOTO_LIBRARY,
        Service::PhotoLibraryAdd => &PHOTO_LIBRARY_ADD,
        Service::ScreenCapture => &SCREEN_CAPTURE,
        Service::SpeechRecognition => &SPEECH_RECOGNITION,
        _ => &MEDIA_CAPTURES,
    }
}
