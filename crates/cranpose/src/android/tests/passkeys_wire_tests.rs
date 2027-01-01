use cranpose_services::{PasskeyAvailability, PasskeyError, base64url_encode};

use super::*;

#[test]
fn android_passkey_availability_maps_known_codes() {
    assert_eq!(availability(0), PasskeyAvailability::Unsupported);
    assert_eq!(availability(1), PasskeyAvailability::Available);
    assert_eq!(availability(-1), PasskeyAvailability::Unsupported);
}

#[test]
fn android_passkey_outcomes_map_errors_and_parse_json() {
    assert_eq!(
        registration_outcome(KIND_CANCELLED, "cancelled"),
        Err(PasskeyError::Cancelled)
    );
    assert_eq!(
        assertion_outcome(KIND_NO_CREDENTIALS, "none"),
        Err(PasskeyError::NoCredentials)
    );
    assert_eq!(
        assertion_outcome(KIND_UNSUPPORTED, "old sdk"),
        Err(PasskeyError::Unsupported)
    );
    assert_eq!(
        registration_outcome(KIND_FAILED, "boom"),
        Err(PasskeyError::Failed("boom".to_owned()))
    );

    let id = base64url_encode(&[1, 2, 3]);
    let client = base64url_encode(br#"{"type":"webauthn.get"}"#);
    let auth = base64url_encode(&[4, 5]);
    let sig = base64url_encode(&[6, 7]);
    let json = format!(
        r#"{{"id":"{id}","rawId":"{id}","response":{{"clientDataJSON":"{client}","authenticatorData":"{auth}","signature":"{sig}"}}}}"#
    );
    let parsed = assertion_outcome(KIND_SUCCEEDED, &json).unwrap();
    assert_eq!(parsed.id, id);
    assert_eq!(parsed.authenticator_data, vec![4, 5]);
    assert_eq!(parsed.signature, vec![6, 7]);
}
