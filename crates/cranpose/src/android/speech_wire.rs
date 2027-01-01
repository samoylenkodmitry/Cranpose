//! Target-independent JNI wire codec for `CranposeSpeech`.

use cranpose_services::{SpeechAvailability, SpeechError, SpeechEvent, SpeechOnDevicePreference};

#[cfg(test)]
pub(crate) const AVAILABILITY_UNSUPPORTED: i32 = 0;
pub(crate) const AVAILABILITY_PERMISSION_REQUIRED: i32 = 1;
pub(crate) const AVAILABILITY_AVAILABLE: i32 = 2;

pub(crate) const ON_DEVICE_PREFER: i32 = 0;
pub(crate) const ON_DEVICE_ALLOW_CLOUD: i32 = 1;
pub(crate) const ON_DEVICE_REQUIRE: i32 = 2;

pub(crate) const EVENT_STARTED: i32 = 0;
pub(crate) const EVENT_PARTIAL: i32 = 1;
pub(crate) const EVENT_FINAL: i32 = 2;
pub(crate) const EVENT_ENDED: i32 = 3;
pub(crate) const EVENT_ERROR: i32 = 4;

pub(crate) const ERR_OK: i32 = 0;
pub(crate) const ERR_UNSUPPORTED: i32 = 1;
pub(crate) const ERR_PERMISSION: i32 = 2;
pub(crate) const ERR_BUSY: i32 = 3;
pub(crate) const ERR_NO_SPEECH: i32 = 4;
pub(crate) const ERR_NETWORK: i32 = 5;
pub(crate) const ERR_AUDIO: i32 = 6;
#[cfg(test)]
pub(crate) const ERR_FAILED: i32 = 7;

pub(crate) const fn decode_availability(code: i32) -> SpeechAvailability {
    match code {
        AVAILABILITY_PERMISSION_REQUIRED => SpeechAvailability::PermissionRequired,
        AVAILABILITY_AVAILABLE => SpeechAvailability::Available,
        _ => SpeechAvailability::Unsupported,
    }
}

pub(crate) const fn encode_on_device(preference: SpeechOnDevicePreference) -> i32 {
    match preference {
        SpeechOnDevicePreference::PreferOnDevice => ON_DEVICE_PREFER,
        SpeechOnDevicePreference::AllowCloud => ON_DEVICE_ALLOW_CLOUD,
        SpeechOnDevicePreference::RequireOnDevice => ON_DEVICE_REQUIRE,
    }
}

pub(crate) fn decode_error(code: i32, detail: &str) -> SpeechError {
    match code {
        ERR_UNSUPPORTED => SpeechError::Unsupported,
        ERR_PERMISSION => SpeechError::PermissionDenied,
        ERR_BUSY => SpeechError::Busy,
        ERR_NO_SPEECH => SpeechError::NoSpeech,
        ERR_NETWORK => SpeechError::Network,
        ERR_AUDIO => SpeechError::Audio,
        _ => SpeechError::Failed(if detail.is_empty() {
            format!("Android speech recognizer error ({code})")
        } else {
            detail.to_owned()
        }),
    }
}

pub(crate) fn decode_start_result(code: i32) -> Result<(), SpeechError> {
    if code == ERR_OK {
        Ok(())
    } else {
        Err(decode_error(code, ""))
    }
}

pub(crate) fn decode_event(kind: i32, error_code: i32, text: String) -> Option<SpeechEvent> {
    match kind {
        EVENT_STARTED => Some(SpeechEvent::Started),
        EVENT_PARTIAL => (!text.is_empty()).then_some(SpeechEvent::PartialTranscript(text)),
        EVENT_FINAL => (!text.is_empty()).then_some(SpeechEvent::FinalTranscript(text)),
        EVENT_ENDED => Some(SpeechEvent::Ended),
        EVENT_ERROR => Some(SpeechEvent::Error(decode_error(error_code, &text))),
        _ => None,
    }
}

#[cfg(test)]
#[path = "tests/speech_wire_tests.rs"]
mod tests;
