//! Browser WebAuthn passkeys through `navigator.credentials.create` and
//! `navigator.credentials.get`.

use std::sync::Arc;

use cranpose_services::{
    PasskeyAssertionResponse, PasskeyAvailability, PasskeyError, PasskeyProvider,
    PasskeyRegistrationResponse, PasskeyRequest, base64url_encode, finish_passkey_assertion,
    finish_passkey_registration, parse_assertion_options, parse_registration_options,
    set_platform_passkey_provider,
};
use js_sys::{Array, ArrayBuffer, Function, Object, Promise, Reflect, Uint8Array};
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;

pub(crate) fn register() {
    set_platform_passkey_provider(Some(Arc::new(WebPasskeys)));
}

struct WebPasskeys;

fn credentials_container() -> Option<JsValue> {
    let window = web_sys::window()?;
    let navigator = window.navigator();
    let creds = Reflect::get(navigator.as_ref(), &JsValue::from_str("credentials")).ok()?;
    if creds.is_null() || creds.is_undefined() {
        return None;
    }
    Some(creds)
}

fn is_webauthn_available() -> bool {
    let Some(window) = web_sys::window() else {
        return false;
    };
    let has_pkc = Reflect::get(window.as_ref(), &JsValue::from_str("PublicKeyCredential"))
        .is_ok_and(|val| !val.is_null() && !val.is_undefined());
    has_pkc && credentials_container().is_some()
}

fn set_prop(obj: &Object, key: &str, value: &JsValue) {
    let _ = Reflect::set(obj.as_ref(), &JsValue::from_str(key), value);
}

fn bytes_to_uint8_array(bytes: &[u8]) -> Uint8Array {
    Uint8Array::from(bytes)
}

fn js_buffer_to_vec(value: &JsValue) -> Option<Vec<u8>> {
    if value.is_null() || value.is_undefined() {
        return None;
    }
    if let Ok(buf) = value.clone().dyn_into::<ArrayBuffer>() {
        return Some(Uint8Array::new(&buf).to_vec());
    }
    if let Ok(view) = value.clone().dyn_into::<Uint8Array>() {
        return Some(view.to_vec());
    }
    None
}

fn map_js_error(error: &JsValue) -> PasskeyError {
    let name = Reflect::get(error, &JsValue::from_str("name"))
        .ok()
        .and_then(|v| v.as_string())
        .unwrap_or_default();
    let message = Reflect::get(error, &JsValue::from_str("message"))
        .ok()
        .and_then(|v| v.as_string())
        .unwrap_or_else(|| "WebAuthn request failed".to_owned());
    match name.as_str() {
        "NotAllowedError" | "AbortError" => PasskeyError::Cancelled,
        "NotSupportedError" => PasskeyError::Unsupported,
        _ => PasskeyError::Failed(message),
    }
}

fn credential_descriptors(ids: &[Vec<u8>]) -> Array {
    let list = Array::new();
    for id in ids {
        let entry = Object::new();
        set_prop(&entry, "type", &JsValue::from_str("public-key"));
        set_prop(&entry, "id", bytes_to_uint8_array(id).as_ref());
        list.push(entry.as_ref());
    }
    list
}

fn default_pub_key_cred_params() -> Array {
    let params = Array::new();
    for alg in [-7_i32, -257_i32] {
        let entry = Object::new();
        set_prop(&entry, "type", &JsValue::from_str("public-key"));
        set_prop(&entry, "alg", &JsValue::from_f64(f64::from(alg)));
        params.push(entry.as_ref());
    }
    params
}

fn credentials_method(method: &str) -> Result<(JsValue, Function), PasskeyError> {
    let creds = credentials_container().ok_or(PasskeyError::Unsupported)?;
    let func = Reflect::get(&creds, &JsValue::from_str(method))
        .ok()
        .and_then(|v| v.dyn_into::<Function>().ok())
        .ok_or(PasskeyError::Unsupported)?;
    Ok((creds, func))
}

impl PasskeyProvider for WebPasskeys {
    fn availability(&self) -> PasskeyAvailability {
        if is_webauthn_available() {
            PasskeyAvailability::Available
        } else {
            PasskeyAvailability::Unsupported
        }
    }

    fn register(&self, request: PasskeyRequest, options_json: &str) {
        let parsed = match parse_registration_options(options_json) {
            Ok(parsed) => parsed,
            Err(err) => {
                finish_passkey_registration(request, Err(err));
                return;
            }
        };
        let (creds, create_fn) = match credentials_method("create") {
            Ok(pair) => pair,
            Err(err) => {
                finish_passkey_registration(request, Err(err));
                return;
            }
        };

        let rp = Object::new();
        set_prop(&rp, "id", &JsValue::from_str(&parsed.rp_id));
        set_prop(&rp, "name", &JsValue::from_str(&parsed.rp_id));

        let user = Object::new();
        set_prop(&user, "id", bytes_to_uint8_array(&parsed.user_id).as_ref());
        set_prop(&user, "name", &JsValue::from_str(&parsed.user_name));
        let display_name = parsed
            .user_display_name
            .as_deref()
            .unwrap_or(&parsed.user_name);
        set_prop(&user, "displayName", &JsValue::from_str(display_name));

        let public_key = Object::new();
        set_prop(&public_key, "rp", rp.as_ref());
        set_prop(&public_key, "user", user.as_ref());
        set_prop(
            &public_key,
            "challenge",
            bytes_to_uint8_array(&parsed.challenge).as_ref(),
        );
        set_prop(
            &public_key,
            "pubKeyCredParams",
            default_pub_key_cred_params().as_ref(),
        );
        if !parsed.exclude_credential_ids.is_empty() {
            set_prop(
                &public_key,
                "excludeCredentials",
                credential_descriptors(&parsed.exclude_credential_ids).as_ref(),
            );
        }

        let options = Object::new();
        set_prop(&options, "publicKey", public_key.as_ref());

        let promise = match create_fn
            .call1(&creds, options.as_ref())
            .and_then(JsCast::dyn_into::<Promise>)
        {
            Ok(promise) => promise,
            Err(err) => {
                finish_passkey_registration(request, Err(map_js_error(&err)));
                return;
            }
        };

        wasm_bindgen_futures::spawn_local(async move {
            let outcome = match JsFuture::from(promise).await {
                Ok(credential) => parse_web_registration(&credential),
                Err(err) => Err(map_js_error(&err)),
            };
            finish_passkey_registration(request, outcome);
        });
    }

    fn authenticate(&self, request: PasskeyRequest, options_json: &str) {
        let parsed = match parse_assertion_options(options_json) {
            Ok(parsed) => parsed,
            Err(err) => {
                finish_passkey_assertion(request, Err(err));
                return;
            }
        };
        let (creds, get_fn) = match credentials_method("get") {
            Ok(pair) => pair,
            Err(err) => {
                finish_passkey_assertion(request, Err(err));
                return;
            }
        };

        let public_key = Object::new();
        set_prop(&public_key, "rpId", &JsValue::from_str(&parsed.rp_id));
        set_prop(
            &public_key,
            "challenge",
            bytes_to_uint8_array(&parsed.challenge).as_ref(),
        );
        if !parsed.allow_credential_ids.is_empty() {
            set_prop(
                &public_key,
                "allowCredentials",
                credential_descriptors(&parsed.allow_credential_ids).as_ref(),
            );
        }

        let options = Object::new();
        set_prop(&options, "publicKey", public_key.as_ref());

        let promise = match get_fn
            .call1(&creds, options.as_ref())
            .and_then(JsCast::dyn_into::<Promise>)
        {
            Ok(promise) => promise,
            Err(err) => {
                finish_passkey_assertion(request, Err(map_js_error(&err)));
                return;
            }
        };

        wasm_bindgen_futures::spawn_local(async move {
            let outcome = match JsFuture::from(promise).await {
                Ok(credential) => parse_web_assertion(&credential),
                Err(err) => Err(map_js_error(&err)),
            };
            finish_passkey_assertion(request, outcome);
        });
    }
}

fn web_required_bytes(object: &JsValue, field: &str) -> Result<Vec<u8>, PasskeyError> {
    Reflect::get(object, &JsValue::from_str(field))
        .ok()
        .and_then(|v| js_buffer_to_vec(&v))
        .ok_or_else(|| PasskeyError::Failed(format!("WebAuthn response missing {field}")))
}

fn parse_web_response_base(
    credential: &JsValue,
) -> Result<(String, Vec<u8>, JsValue, String), PasskeyError> {
    let raw_id = web_required_bytes(credential, "rawId")?;
    let id = Reflect::get(credential, &JsValue::from_str("id"))
        .ok()
        .and_then(|v| v.as_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| base64url_encode(&raw_id));
    let response = Reflect::get(credential, &JsValue::from_str("response"))
        .map_err(|_| PasskeyError::Failed("WebAuthn credential missing response".to_owned()))?;
    let client_bytes = web_required_bytes(&response, "clientDataJSON")?;
    let client_data_json = String::from_utf8(client_bytes).map_err(|_| {
        PasskeyError::Failed("WebAuthn clientDataJSON is not valid UTF-8".to_owned())
    })?;
    Ok((id, raw_id, response, client_data_json))
}

fn parse_web_registration(
    credential: &JsValue,
) -> Result<PasskeyRegistrationResponse, PasskeyError> {
    let (id, raw_id, response, client_data_json) = parse_web_response_base(credential)?;
    let attestation_object = web_required_bytes(&response, "attestationObject")?;
    Ok(PasskeyRegistrationResponse {
        id,
        raw_id,
        client_data_json,
        attestation_object,
    })
}

fn parse_web_assertion(credential: &JsValue) -> Result<PasskeyAssertionResponse, PasskeyError> {
    let (id, raw_id, response, client_data_json) = parse_web_response_base(credential)?;
    let authenticator_data = web_required_bytes(&response, "authenticatorData")?;
    let signature = web_required_bytes(&response, "signature")?;
    let user_handle = Reflect::get(&response, &JsValue::from_str("userHandle"))
        .ok()
        .and_then(|v| js_buffer_to_vec(&v))
        .unwrap_or_default();
    Ok(PasskeyAssertionResponse {
        id,
        raw_id,
        client_data_json,
        authenticator_data,
        signature,
        user_handle,
    })
}
