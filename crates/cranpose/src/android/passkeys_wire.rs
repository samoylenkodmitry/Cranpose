//! Wire decoding for `CranposePasskeys` JNI callbacks. Kept target-independent
//! so unit tests run on every host.

use cranpose_services::{
    PasskeyAssertionResponse, PasskeyAvailability, PasskeyError, PasskeyRegistrationResponse,
    parse_assertion_response_json, parse_registration_response_json,
};

pub(crate) const KIND_SUCCEEDED: i32 = 0;
pub(crate) const KIND_CANCELLED: i32 = 1;
pub(crate) const KIND_NO_CREDENTIALS: i32 = 2;
pub(crate) const KIND_UNSUPPORTED: i32 = 3;
pub(crate) const KIND_FAILED: i32 = 4;

pub(crate) fn availability(code: i32) -> PasskeyAvailability {
    match code {
        1 => PasskeyAvailability::Available,
        _ => PasskeyAvailability::Unsupported,
    }
}

fn decode_outcome<T>(
    kind: i32,
    payload: &str,
    parse: impl FnOnce(&str) -> Result<T, PasskeyError>,
) -> Result<T, PasskeyError> {
    match kind {
        KIND_SUCCEEDED => parse(payload),
        KIND_CANCELLED => Err(PasskeyError::Cancelled),
        KIND_NO_CREDENTIALS => Err(PasskeyError::NoCredentials),
        KIND_UNSUPPORTED => Err(PasskeyError::Unsupported),
        KIND_FAILED => Err(PasskeyError::Failed(payload.to_owned())),
        _ => Err(PasskeyError::Failed(
            "unexpected Android passkey status".to_owned(),
        )),
    }
}

pub(crate) fn registration_outcome(
    kind: i32,
    payload: &str,
) -> Result<PasskeyRegistrationResponse, PasskeyError> {
    decode_outcome(kind, payload, parse_registration_response_json)
}

pub(crate) fn assertion_outcome(
    kind: i32,
    payload: &str,
) -> Result<PasskeyAssertionResponse, PasskeyError> {
    decode_outcome(kind, payload, parse_assertion_response_json)
}

#[cfg(test)]
#[path = "tests/passkeys_wire_tests.rs"]
mod tests;
