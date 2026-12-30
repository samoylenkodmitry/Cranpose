use std::{
    future::Future,
    pin::Pin,
    sync::{Arc, Mutex},
    task::{Context, Poll, Wake, Waker},
};

use super::*;
use crate::{LifecycleState, dispatch_lifecycle_state};

static TEST_LOCK: Mutex<()> = Mutex::new(());

struct NoopWake;
impl Wake for NoopWake {
    fn wake(self: Arc<Self>) {}
}

fn poll_once<F: Future + Unpin>(future: &mut F) -> Poll<F::Output> {
    let waker = Waker::from(Arc::new(NoopWake));
    let mut cx = Context::from_waker(&waker);
    Pin::new(future).poll(&mut cx)
}

struct StubProvider {
    registered: Mutex<Vec<(PasskeyRequest, String)>>,
    authenticated: Mutex<Vec<(PasskeyRequest, String)>>,
}

impl StubProvider {
    fn new() -> Self {
        Self {
            registered: Mutex::new(Vec::new()),
            authenticated: Mutex::new(Vec::new()),
        }
    }
}

impl PasskeyProvider for StubProvider {
    fn availability(&self) -> PasskeyAvailability {
        PasskeyAvailability::Available
    }

    fn register(&self, request: PasskeyRequest, options_json: &str) {
        self.registered
            .lock()
            .unwrap()
            .push((request, options_json.to_owned()));
    }

    fn authenticate(&self, request: PasskeyRequest, options_json: &str) {
        self.authenticated
            .lock()
            .unwrap()
            .push((request, options_json.to_owned()));
    }
}

struct Guard;
impl Drop for Guard {
    fn drop(&mut self) {
        set_platform_passkey_provider(None);
        dispatch_lifecycle_state(LifecycleState::Resumed);
    }
}

#[test]
fn unsupported_without_provider_and_rejects_invalid_json() {
    let _lock = TEST_LOCK.lock().unwrap();
    let _guard = Guard;
    set_platform_passkey_provider(None);
    assert_eq!(passkey_availability(), PasskeyAvailability::Unsupported);

    let mut reg = register_passkey(r#"{"rp":{"id":"telegram.org"}}"#);
    assert_eq!(
        poll_once(&mut reg),
        Poll::Ready(Err(PasskeyError::Unsupported))
    );

    let provider = Arc::new(StubProvider::new());
    set_platform_passkey_provider(Some(provider));
    assert_eq!(passkey_availability(), PasskeyAvailability::Available);

    let mut bad = authenticate_passkey("not-json");
    assert!(matches!(
        poll_once(&mut bad),
        Poll::Ready(Err(PasskeyError::InvalidOptions(_)))
    ));
}

#[test]
fn registration_waits_for_foreground_enforces_single_prompt_and_resolves() {
    let _lock = TEST_LOCK.lock().unwrap();
    let _guard = Guard;
    dispatch_lifecycle_state(LifecycleState::Paused);

    let provider = Arc::new(StubProvider::new());
    set_platform_passkey_provider(Some(Arc::clone(&provider) as _));

    let mut future = register_passkey(r#"{"publicKey":{"rp":{"id":"telegram.org"}}}"#);
    assert!(provider.registered.lock().unwrap().is_empty());
    assert!(matches!(poll_once(&mut future), Poll::Pending));

    // Concurrent second request fails fast with Busy.
    let mut second = authenticate_passkey(r#"{"rpId":"telegram.org"}"#);
    assert_eq!(poll_once(&mut second), Poll::Ready(Err(PasskeyError::Busy)));

    // Returning to foreground dispatches the waiting prompt.
    dispatch_lifecycle_state(LifecycleState::Resumed);
    let (req, json) = provider.registered.lock().unwrap().pop().unwrap();
    assert!(json.contains("telegram.org"));

    let expected = PasskeyRegistrationResponse {
        id: "cred-1".into(),
        raw_id: vec![1, 2, 3],
        client_data_json: r#"{"type":"webauthn.create"}"#.into(),
        attestation_object: vec![9, 8, 7],
    };
    finish_passkey_registration(req, Ok(expected.clone()));
    assert_eq!(poll_once(&mut future), Poll::Ready(Ok(expected)));
}

#[test]
fn clearing_provider_fails_active_assertion_prompt() {
    let _lock = TEST_LOCK.lock().unwrap();
    let _guard = Guard;
    dispatch_lifecycle_state(LifecycleState::Resumed);

    let provider = Arc::new(StubProvider::new());
    set_platform_passkey_provider(Some(Arc::clone(&provider) as _));

    let mut future = authenticate_passkey(r#"{"rpId":"telegram.org","challenge":"AQID"}"#);
    assert_eq!(provider.authenticated.lock().unwrap().len(), 1);
    assert!(matches!(poll_once(&mut future), Poll::Pending));

    set_platform_passkey_provider(None);
    assert_eq!(
        poll_once(&mut future),
        Poll::Ready(Err(PasskeyError::Unsupported))
    );
}

#[test]
fn parses_webauthn_options_and_android_credential_responses() {
    let challenge = base64url_encode(b"challenge-bytes-123");
    let user_id = base64url_encode(b"1:42");
    let cred_id = base64url_encode(&[0xAA, 0xBB, 0xCC, 0xDD]);
    let reg_opts = format!(
        r#"{{"publicKey":{{"rp":{{"id":"telegram.org","name":"Telegram"}},"challenge":"{challenge}","user":{{"id":"{user_id}","name":"@alice","displayName":"Alice"}},"excludeCredentials":[{{"id":"{cred_id}","type":"public-key"}}]}}}}"#
    );
    let parsed_reg = parse_registration_options(&reg_opts).unwrap();
    assert_eq!(parsed_reg.rp_id, "telegram.org");
    assert_eq!(parsed_reg.challenge, b"challenge-bytes-123");
    assert_eq!(parsed_reg.user_id, b"1:42");
    assert_eq!(parsed_reg.user_name, "@alice");
    assert_eq!(
        parsed_reg.exclude_credential_ids,
        vec![vec![0xAA, 0xBB, 0xCC, 0xDD]]
    );

    let auth_opts = format!(
        r#"{{"publicKey":{{"rpId":"telegram.org","challenge":"{challenge}","allowCredentials":[{{"id":"{cred_id}","type":"public-key"}}]}}}}"#
    );
    let parsed_auth = parse_assertion_options(&auth_opts).unwrap();
    assert_eq!(parsed_auth.rp_id, "telegram.org");
    assert_eq!(parsed_auth.challenge, b"challenge-bytes-123");
    assert_eq!(
        parsed_auth.allow_credential_ids,
        vec![vec![0xAA, 0xBB, 0xCC, 0xDD]]
    );

    let client_data_b64 = base64url_encode(br#"{"type":"webauthn.get","challenge":"x"}"#);
    let auth_data_b64 = base64url_encode(&[1, 2, 3, 4]);
    let sig_b64 = base64url_encode(&[5, 6, 7]);
    let assertion_json = format!(
        r#"{{"id":"{cred_id}","rawId":"{cred_id}","response":{{"clientDataJSON":"{client_data_b64}","authenticatorData":"{auth_data_b64}","signature":"{sig_b64}","userHandle":"{user_id}"}}}}"#
    );
    let assertion = parse_assertion_response_json(&assertion_json).unwrap();
    assert_eq!(assertion.id, cred_id);
    assert_eq!(assertion.raw_id, vec![0xAA, 0xBB, 0xCC, 0xDD]);
    assert_eq!(
        assertion.client_data_json,
        r#"{"type":"webauthn.get","challenge":"x"}"#
    );
    assert_eq!(assertion.authenticator_data, vec![1, 2, 3, 4]);
    assert_eq!(assertion.signature, vec![5, 6, 7]);
    assert_eq!(assertion.user_handle, b"1:42");

    let att_b64 = base64url_encode(&[0xD1, 0xD2, 0xD3]);
    let reg_resp_json = format!(
        r#"{{"id":"{cred_id}","rawId":"{cred_id}","response":{{"clientDataJSON":"{client_data_b64}","attestationObject":"{att_b64}"}}}}"#
    );
    let reg = parse_registration_response_json(&reg_resp_json).unwrap();
    assert_eq!(reg.id, cred_id);
    assert_eq!(reg.attestation_object, vec![0xD1, 0xD2, 0xD3]);
}
