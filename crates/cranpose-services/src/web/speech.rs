//! Browser speech recognition via the Web Speech API
//! (`window.SpeechRecognition` or `window.webkitSpeechRecognition`), adopted
//! lazily on first call so pages that do not dictate link zero code from this
//! module.

use std::sync::Arc;

use js_sys::{Array, Function, Reflect};
use wasm_bindgen::{JsCast, JsValue, closure::Closure};

use crate::speech::{
    SpeechAvailability, SpeechBackend, SpeechBackendRef, SpeechError, SpeechEvent, SpeechRequest,
    publish_speech_event,
};

struct WebSpeechSession {
    recognizer: JsValue,
    _on_start: Closure<dyn FnMut()>,
    _on_result: Closure<dyn FnMut(JsValue)>,
    _on_error: Closure<dyn FnMut(JsValue)>,
    _on_end: Closure<dyn FnMut()>,
}

#[derive(Default)]
struct ActiveSpeech(Option<WebSpeechSession>);

pub(crate) fn backend() -> Option<SpeechBackendRef> {
    recognition_constructor()?;
    Some(Arc::new(WebSpeech))
}

fn recognition_constructor() -> Option<Function> {
    let window = web_sys::window()?;
    for name in ["SpeechRecognition", "webkitSpeechRecognition"] {
        if let Ok(value) = Reflect::get(window.as_ref(), &JsValue::from_str(name))
            && let Ok(ctor) = value.dyn_into::<Function>()
        {
            return Some(ctor);
        }
    }
    None
}

fn set_prop(target: &JsValue, key: &str, value: &JsValue) {
    let _ = Reflect::set(target, &JsValue::from_str(key), value);
}

fn call_method(target: &JsValue, name: &str) -> Result<(), SpeechError> {
    let func = Reflect::get(target, &JsValue::from_str(name))
        .ok()
        .and_then(|v| v.dyn_into::<Function>().ok())
        .ok_or(SpeechError::Unsupported)?;
    func.call0(target)
        .map(|_| ())
        .map_err(|err| SpeechError::Failed(format!("Web Speech {name} failed: {err:?}")))
}

fn take_active() -> Option<WebSpeechSession> {
    crate::thread_state::with(|state| {
        state
            .page
            .speech
            .with_mut_if_init(|slot: &mut ActiveSpeech| slot.0.take())
            .flatten()
    })
}

fn map_web_error(code: &str) -> Option<SpeechError> {
    match code {
        "aborted" => None,
        "not-allowed" | "service-not-allowed" => Some(SpeechError::PermissionDenied),
        "no-speech" => Some(SpeechError::NoSpeech),
        "network" => Some(SpeechError::Network),
        "audio-capture" => Some(SpeechError::Audio),
        "language-not-supported" => Some(SpeechError::Unsupported),
        other => Some(SpeechError::Failed(other.to_owned())),
    }
}

fn js_index(value: Option<f64>) -> u32 {
    let Some(n) = value else {
        return 0;
    };
    if !n.is_finite() || n <= 0.0 {
        return 0;
    }
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped to non-negative integer range of SpeechRecognitionResultList length"
    )]
    let out = n.min(f64::from(u32::MAX)) as u32;
    out
}

fn handle_result_event(event: &JsValue) {
    let Ok(results) = Reflect::get(event, &JsValue::from_str("results")) else {
        return;
    };
    let len = js_index(
        Reflect::get(&results, &JsValue::from_str("length"))
            .ok()
            .and_then(|v| v.as_f64()),
    );
    if len == 0 {
        return;
    }
    let start = js_index(
        Reflect::get(event, &JsValue::from_str("resultIndex"))
            .ok()
            .and_then(|v| v.as_f64()),
    );
    let mut final_buf = String::new();
    let mut interim_buf = String::new();
    for idx in start..len {
        let Ok(result) = Reflect::get(&results, &JsValue::from_f64(f64::from(idx))) else {
            continue;
        };
        let is_final = Reflect::get(&result, &JsValue::from_str("isFinal"))
            .ok()
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let Ok(alt) = Reflect::get(&result, &JsValue::from_f64(0.0)) else {
            continue;
        };
        let Some(transcript) = Reflect::get(&alt, &JsValue::from_str("transcript"))
            .ok()
            .and_then(|v| v.as_string())
        else {
            continue;
        };
        if is_final {
            final_buf.push_str(&transcript);
        } else {
            interim_buf.push_str(&transcript);
        }
    }
    let trimmed_final = final_buf.trim();
    if !trimmed_final.is_empty() {
        publish_speech_event(SpeechEvent::FinalTranscript(trimmed_final.to_owned()));
    }
    let trimmed_interim = interim_buf.trim();
    if !trimmed_interim.is_empty() {
        publish_speech_event(SpeechEvent::PartialTranscript(trimmed_interim.to_owned()));
    }
}

struct WebSpeech;

impl SpeechBackend for WebSpeech {
    fn availability(&self) -> SpeechAvailability {
        if recognition_constructor().is_some() {
            SpeechAvailability::Available
        } else {
            SpeechAvailability::Unsupported
        }
    }

    fn start(&self, request: &SpeechRequest) -> Result<(), SpeechError> {
        let ctor = recognition_constructor().ok_or(SpeechError::Unsupported)?;
        if let Some(prev) = take_active() {
            let _ = call_method(&prev.recognizer, "abort");
        }
        let recognizer = Reflect::construct(&ctor, &Array::new())
            .map_err(|err| SpeechError::Failed(format!("SpeechRecognition init: {err:?}")))?;
        set_prop(&recognizer, "continuous", &JsValue::from_bool(false));
        set_prop(
            &recognizer,
            "interimResults",
            &JsValue::from_bool(request.partial_results.reports_partial()),
        );
        set_prop(&recognizer, "maxAlternatives", &JsValue::from_f64(1.0));
        if let Some(locale) = &request.locale {
            set_prop(&recognizer, "lang", &JsValue::from_str(locale));
        }

        let on_start = Closure::wrap(Box::new(|| {
            publish_speech_event(SpeechEvent::Started);
        }) as Box<dyn FnMut()>);
        let on_result = Closure::wrap(Box::new(|event: JsValue| {
            handle_result_event(&event);
        }) as Box<dyn FnMut(JsValue)>);
        let on_error = Closure::wrap(Box::new(|event: JsValue| {
            let code = Reflect::get(&event, &JsValue::from_str("error"))
                .ok()
                .and_then(|v| v.as_string())
                .unwrap_or_else(|| "unknown".to_owned());
            if let Some(err) = map_web_error(&code) {
                publish_speech_event(SpeechEvent::Error(err));
            }
        }) as Box<dyn FnMut(JsValue)>);
        let on_end = Closure::wrap(Box::new(|| {
            let _ = take_active();
            publish_speech_event(SpeechEvent::Ended);
        }) as Box<dyn FnMut()>);

        set_prop(&recognizer, "onstart", on_start.as_ref());
        set_prop(&recognizer, "onresult", on_result.as_ref());
        set_prop(&recognizer, "onerror", on_error.as_ref());
        set_prop(&recognizer, "onend", on_end.as_ref());

        call_method(&recognizer, "start")?;

        crate::thread_state::with(|state| {
            state.page.speech.with_mut(|slot: &mut ActiveSpeech| {
                slot.0 = Some(WebSpeechSession {
                    recognizer,
                    _on_start: on_start,
                    _on_result: on_result,
                    _on_error: on_error,
                    _on_end: on_end,
                });
            });
        });
        Ok(())
    }

    fn stop(&self) -> Result<(), SpeechError> {
        let recognizer = crate::thread_state::with(|state| {
            state
                .page
                .speech
                .with(|slot: &ActiveSpeech| slot.0.as_ref().map(|s| s.recognizer.clone()))
                .flatten()
        });
        if let Some(recognizer) = recognizer {
            call_method(&recognizer, "stop")?;
        }
        Ok(())
    }

    fn cancel(&self) {
        if let Some(session) = take_active() {
            let _ = call_method(&session.recognizer, "abort");
        }
    }
}
