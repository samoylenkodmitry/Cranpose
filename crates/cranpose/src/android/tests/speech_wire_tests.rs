use cranpose_services::{SpeechAvailability, SpeechError, SpeechEvent, SpeechOnDevicePreference};

use super::{
    AVAILABILITY_AVAILABLE, AVAILABILITY_PERMISSION_REQUIRED, AVAILABILITY_UNSUPPORTED, ERR_AUDIO,
    ERR_BUSY, ERR_FAILED, ERR_NETWORK, ERR_NO_SPEECH, ERR_OK, ERR_PERMISSION, ERR_UNSUPPORTED,
    EVENT_ENDED, EVENT_ERROR, EVENT_FINAL, EVENT_PARTIAL, EVENT_STARTED, ON_DEVICE_ALLOW_CLOUD,
    ON_DEVICE_PREFER, ON_DEVICE_REQUIRE, decode_availability, decode_error, decode_event,
    decode_start_result, encode_on_device,
};

#[test]
fn availability_and_on_device_round_trip() {
    assert_eq!(
        decode_availability(AVAILABILITY_UNSUPPORTED),
        SpeechAvailability::Unsupported
    );
    assert_eq!(
        decode_availability(AVAILABILITY_PERMISSION_REQUIRED),
        SpeechAvailability::PermissionRequired
    );
    assert_eq!(
        decode_availability(AVAILABILITY_AVAILABLE),
        SpeechAvailability::Available
    );
    assert_eq!(decode_availability(99), SpeechAvailability::Unsupported);

    assert_eq!(
        encode_on_device(SpeechOnDevicePreference::PreferOnDevice),
        ON_DEVICE_PREFER
    );
    assert_eq!(
        encode_on_device(SpeechOnDevicePreference::AllowCloud),
        ON_DEVICE_ALLOW_CLOUD
    );
    assert_eq!(
        encode_on_device(SpeechOnDevicePreference::RequireOnDevice),
        ON_DEVICE_REQUIRE
    );
}

#[test]
fn error_and_event_decoding_handles_every_variant() {
    assert_eq!(decode_start_result(ERR_OK), Ok(()));
    assert_eq!(
        decode_start_result(ERR_UNSUPPORTED),
        Err(SpeechError::Unsupported)
    );
    assert_eq!(
        decode_start_result(ERR_PERMISSION),
        Err(SpeechError::PermissionDenied)
    );
    assert_eq!(decode_start_result(ERR_BUSY), Err(SpeechError::Busy));
    assert_eq!(
        decode_start_result(ERR_NO_SPEECH),
        Err(SpeechError::NoSpeech)
    );
    assert_eq!(decode_start_result(ERR_NETWORK), Err(SpeechError::Network));
    assert_eq!(decode_start_result(ERR_AUDIO), Err(SpeechError::Audio));
    assert_eq!(
        decode_error(ERR_FAILED, "recognizer crashed"),
        SpeechError::Failed("recognizer crashed".to_owned())
    );

    assert_eq!(
        decode_event(EVENT_STARTED, 0, String::new()),
        Some(SpeechEvent::Started)
    );
    assert_eq!(
        decode_event(EVENT_PARTIAL, 0, "hello".to_owned()),
        Some(SpeechEvent::PartialTranscript("hello".to_owned()))
    );
    assert_eq!(decode_event(EVENT_PARTIAL, 0, String::new()), None);
    assert_eq!(
        decode_event(EVENT_FINAL, 0, "hello world".to_owned()),
        Some(SpeechEvent::FinalTranscript("hello world".to_owned()))
    );
    assert_eq!(
        decode_event(EVENT_ENDED, 0, String::new()),
        Some(SpeechEvent::Ended)
    );
    assert_eq!(
        decode_event(EVENT_ERROR, ERR_NETWORK, "offline".to_owned()),
        Some(SpeechEvent::Error(SpeechError::Network))
    );
    assert_eq!(decode_event(99, 0, String::new()), None);
}
