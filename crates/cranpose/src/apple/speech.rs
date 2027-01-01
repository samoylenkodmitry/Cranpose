#![expect(
    unsafe_code,
    reason = "Objective-C FFI into Apple Speech (SFSpeechRecognizer) and AVAudioEngine"
)]

//! Speech-to-text dictation on iOS and macOS through Apple's `Speech`
//! framework (`SFSpeechRecognizer`, `SFSpeechAudioBufferRecognitionRequest`)
//! and `AVAudioEngine`, active when the application declares
//! `Use::speech_recognition(...)` and enables `cranpose`'s `speech` feature.

use std::{
    ptr::NonNull,
    sync::{Arc, Mutex, OnceLock, PoisonError},
};

use block2::RcBlock;
use cranpose_services::{
    SpeechAvailability, SpeechBackend, SpeechError, SpeechEvent, SpeechOnDevicePreference,
    SpeechPartialMode, SpeechRequest, SpeechSession, set_platform_speech,
};
use dispatch2::DispatchQueue;
use objc2::{AnyThread, rc::Retained};
use objc2_avf_audio::{AVAudioEngine, AVAudioPCMBuffer, AVAudioTime};
use objc2_foundation::{NSError, NSLocale, NSString};
use objc2_speech::{
    SFSpeechAudioBufferRecognitionRequest, SFSpeechRecognitionResult, SFSpeechRecognitionTask,
    SFSpeechRecognitionTaskHint, SFSpeechRecognizer, SFSpeechRecognizerAuthorizationStatus,
};

use crate::capabilities::Backend;

const TAP_BUFFER_FRAMES: u32 = 1024;

type TapBlock = RcBlock<dyn Fn(NonNull<AVAudioPCMBuffer>, NonNull<AVAudioTime>)>;

#[doc(hidden)]
pub const SPEECH_RECOGNITION: Backend = Backend::new(|_| {
    set_platform_speech(Some(Arc::new(AppleSpeech)));
});

struct ActiveSession {
    id: SpeechSession,
    engine: Retained<AVAudioEngine>,
    request: Retained<SFSpeechAudioBufferRecognitionRequest>,
    task: Retained<SFSpeechRecognitionTask>,
    _recognizer: Retained<SFSpeechRecognizer>,
    _tap_block: TapBlock,
    _result_block: RcBlock<dyn Fn(*mut SFSpeechRecognitionResult, *mut NSError)>,
    finishing: bool,
}

// SAFETY: `ActiveSession` is created, mutated, and dropped exclusively on
// `DispatchQueue::main()`.
unsafe impl Send for ActiveSession {}

static ACTIVE: OnceLock<Mutex<Option<ActiveSession>>> = OnceLock::new();

fn active_slot() -> &'static Mutex<Option<ActiveSession>> {
    ACTIVE.get_or_init(|| Mutex::new(None))
}

fn lock_active() -> std::sync::MutexGuard<'static, Option<ActiveSession>> {
    active_slot().lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum StopMode {
    Finish,
    Cancel,
}

fn teardown_session_on_main(session: ActiveSession, mode: StopMode) {
    // SAFETY: called on the main dispatch queue while `engine` and `task` are live.
    unsafe {
        if !session.finishing {
            session.engine.inputNode().removeTapOnBus(0);
            session.engine.stop();
            session.request.endAudio();
        }
        match mode {
            StopMode::Cancel => session.task.cancel(),
            StopMode::Finish if !session.finishing => session.task.finish(),
            StopMode::Finish => {}
        }
    }
    #[cfg(target_os = "ios")]
    if let Err(err) = super::audio_session::hold_for_recording(false) {
        log::warn!("cranpose speech: releasing iOS audio session failed: {err}");
    }
}

fn stop_audio_capture_on_main(session: &mut ActiveSession) {
    if session.finishing {
        return;
    }
    session.finishing = true;
    // SAFETY: called on the main dispatch queue while `engine` and `request` are live.
    unsafe {
        session.engine.inputNode().removeTapOnBus(0);
        session.engine.stop();
        session.request.endAudio();
        session.task.finish();
    }
}

fn finish_session_by_id_on_main(session_id: SpeechSession, mode: StopMode) -> bool {
    let taken = {
        let mut guard = lock_active();
        if guard.as_ref().is_some_and(|s| s.id == session_id) {
            guard.take()
        } else {
            None
        }
    };
    let Some(session) = taken else {
        return false;
    };
    teardown_session_on_main(session, mode);
    true
}

fn create_recognizer(locale: Option<&str>) -> Option<Retained<SFSpeechRecognizer>> {
    match locale {
        Some(tag) if !tag.is_empty() => {
            let ns_tag = NSString::from_str(tag);
            let ns_locale = NSLocale::initWithLocaleIdentifier(NSLocale::alloc(), &ns_tag);
            // SAFETY: valid `NSLocale` passed to designated initializer.
            unsafe { SFSpeechRecognizer::initWithLocale(SFSpeechRecognizer::alloc(), &ns_locale) }
        }
        _ => {
            // SAFETY: default locale initializer.
            unsafe { SFSpeechRecognizer::init(SFSpeechRecognizer::alloc()) }
        }
    }
}

fn fail_session_start(session_id: SpeechSession, error: SpeechError) {
    session_id.publish(SpeechEvent::Error(error));
    session_id.publish(SpeechEvent::Ended);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum OnDeviceSupport {
    Unavailable,
    Available,
}

fn prepare_recognizer(
    request: &SpeechRequest,
) -> Result<(Retained<SFSpeechRecognizer>, OnDeviceSupport), SpeechError> {
    let recognizer =
        create_recognizer(request.locale.as_deref()).ok_or(SpeechError::Unsupported)?;
    // SAFETY: querying availability properties on a live recognizer.
    let (available, supports_on_device) = unsafe {
        (
            recognizer.isAvailable(),
            recognizer.supportsOnDeviceRecognition(),
        )
    };
    if !available {
        return Err(SpeechError::Unsupported);
    }
    if request.on_device == SpeechOnDevicePreference::RequireOnDevice && !supports_on_device {
        return Err(SpeechError::Unsupported);
    }
    let support = if supports_on_device {
        OnDeviceSupport::Available
    } else {
        OnDeviceSupport::Unavailable
    };
    Ok((recognizer, support))
}

fn start_audio_capture(
    request: &SpeechRequest,
    on_device_support: OnDeviceSupport,
) -> Result<
    (
        Retained<SFSpeechAudioBufferRecognitionRequest>,
        Retained<AVAudioEngine>,
        TapBlock,
    ),
    SpeechError,
> {
    #[cfg(target_os = "ios")]
    if let Err(err) = super::audio_session::hold_for_recording(true) {
        log::warn!("cranpose speech: holding iOS audio session failed: {err}");
        return Err(SpeechError::Audio);
    }

    // SAFETY: configuring `SFSpeechAudioBufferRecognitionRequest` and `AVAudioEngine`
    // on the main thread.
    unsafe {
        let sf_request = SFSpeechAudioBufferRecognitionRequest::new();
        sf_request.setShouldReportPartialResults(request.partial_results.reports_partial());
        sf_request.setTaskHint(SFSpeechRecognitionTaskHint::Search);
        let require_on_device = match request.on_device {
            SpeechOnDevicePreference::RequireOnDevice => true,
            SpeechOnDevicePreference::PreferOnDevice => {
                on_device_support == OnDeviceSupport::Available
            }
            SpeechOnDevicePreference::AllowCloud => false,
        };
        sf_request.setRequiresOnDeviceRecognition(require_on_device);

        let engine = AVAudioEngine::new();
        let input = engine.inputNode();
        let format = input.outputFormatForBus(0);
        let sample_rate = format.sampleRate();
        let channels = format.channelCount();
        if !sample_rate.is_finite() || sample_rate <= 0.0 || channels == 0 {
            #[cfg(target_os = "ios")]
            let _ = super::audio_session::hold_for_recording(false);
            return Err(SpeechError::Audio);
        }

        let tap_request = sf_request.clone();
        let tap_block: TapBlock = RcBlock::new(
            move |buffer: NonNull<AVAudioPCMBuffer>, _time: NonNull<AVAudioTime>| {
                tap_request.appendAudioPCMBuffer(buffer.as_ref());
            },
        );
        input.installTapOnBus_bufferSize_format_block(
            0,
            TAP_BUFFER_FRAMES,
            Some(&format),
            RcBlock::as_ptr(&tap_block),
        );
        engine.prepare();
        if let Err(err) = engine.startAndReturnError() {
            input.removeTapOnBus(0);
            #[cfg(target_os = "ios")]
            let _ = super::audio_session::hold_for_recording(false);
            return Err(SpeechError::Failed(err.localizedDescription().to_string()));
        }
        Ok((sf_request, engine, tap_block))
    }
}

fn handle_result_error(session_id: SpeechSession, code: isize, desc: String) {
    DispatchQueue::main().exec_async(move || {
        let was_finishing = lock_active()
            .as_ref()
            .is_some_and(|s| s.id == session_id && s.finishing);
        if finish_session_by_id_on_main(session_id, StopMode::Cancel) {
            // Code 216 / 301 are Apple cancellation codes emitted after stop/cancel.
            if !was_finishing && code != 216 && code != 301 {
                let mapped = if code == 1110 {
                    SpeechError::NoSpeech
                } else {
                    SpeechError::Failed(desc)
                };
                session_id.publish(SpeechEvent::Error(mapped));
            }
            session_id.publish(SpeechEvent::Ended);
        }
    });
}

fn make_result_handler(
    session_id: SpeechSession,
    partial_mode: SpeechPartialMode,
) -> RcBlock<dyn Fn(*mut SFSpeechRecognitionResult, *mut NSError)> {
    RcBlock::new(
        move |result: *mut SFSpeechRecognitionResult, error: *mut NSError| {
            let mut is_final = false;
            if !result.is_null() {
                // SAFETY: Speech framework guarantees non-null result is valid during callback.
                let (text, final_flag) = unsafe {
                    let res = &*result;
                    (
                        res.bestTranscription().formattedString().to_string(),
                        res.isFinal(),
                    )
                };
                is_final = final_flag;
                let trimmed = text.trim();
                if !trimmed.is_empty() {
                    if is_final {
                        session_id.publish(SpeechEvent::FinalTranscript(trimmed.to_owned()));
                    } else if partial_mode.reports_partial() {
                        session_id.publish(SpeechEvent::PartialTranscript(trimmed.to_owned()));
                    }
                }
            }
            if !error.is_null() {
                // SAFETY: Speech framework guarantees non-null NSError is valid during callback.
                let (code, desc) = unsafe {
                    let err = &*error;
                    (err.code(), err.localizedDescription().to_string())
                };
                handle_result_error(session_id, code, desc);
            } else if is_final {
                DispatchQueue::main().exec_async(move || {
                    if finish_session_by_id_on_main(session_id, StopMode::Finish) {
                        session_id.publish(SpeechEvent::Ended);
                    }
                });
            }
        },
    )
}

fn cancel_obsolete_capture_on_main() {
    let obsolete = {
        let mut active = lock_active();
        active.take_if(|session| !session.id.is_current())
    };
    if let Some(session) = obsolete {
        teardown_session_on_main(session, StopMode::Cancel);
    }
}

fn begin_authorized_session_on_main(session_id: SpeechSession, request: SpeechRequest) {
    if !session_id.is_current() {
        return;
    }
    cancel_obsolete_capture_on_main();
    let (recognizer, on_device_support) = match prepare_recognizer(&request) {
        Ok(pair) => pair,
        Err(error) => {
            fail_session_start(session_id, error);
            return;
        }
    };
    if !session_id.is_current() {
        return;
    }
    let (sf_request, engine, tap_block) = match start_audio_capture(&request, on_device_support) {
        Ok(capture) => capture,
        Err(error) => {
            fail_session_start(session_id, error);
            return;
        }
    };

    let result_block = make_result_handler(session_id, request.partial_results);
    // SAFETY: `sf_request` and `result_block` are retained in `ActiveSession`.
    let task =
        unsafe { recognizer.recognitionTaskWithRequest_resultHandler(&sf_request, &result_block) };

    *lock_active() = Some(ActiveSession {
        id: session_id,
        engine,
        request: sf_request,
        task,
        _recognizer: recognizer,
        _tap_block: tap_block,
        _result_block: result_block,
        finishing: false,
    });
    session_id.publish(SpeechEvent::Started);
}

struct AppleSpeech;

impl SpeechBackend for AppleSpeech {
    fn availability(&self) -> SpeechAvailability {
        // SAFETY: class method querying process speech authorization state.
        let status = unsafe { SFSpeechRecognizer::authorizationStatus() };
        match status {
            SFSpeechRecognizerAuthorizationStatus::Restricted => SpeechAvailability::Unsupported,
            SFSpeechRecognizerAuthorizationStatus::NotDetermined
            | SFSpeechRecognizerAuthorizationStatus::Denied => {
                SpeechAvailability::PermissionRequired
            }
            SFSpeechRecognizerAuthorizationStatus::Authorized => {
                // SAFETY: querying default recognizer availability without starting audio.
                let available =
                    create_recognizer(None).is_some_and(|rec| unsafe { rec.isAvailable() });
                if available {
                    SpeechAvailability::Available
                } else {
                    SpeechAvailability::Unsupported
                }
            }
            _ => SpeechAvailability::Unsupported,
        }
    }

    fn start(&self, request: &SpeechRequest) -> Result<(), SpeechError> {
        // SAFETY: class method querying process speech authorization state.
        let status = unsafe { SFSpeechRecognizer::authorizationStatus() };
        match status {
            SFSpeechRecognizerAuthorizationStatus::Denied
            | SFSpeechRecognizerAuthorizationStatus::Restricted => {
                return Err(SpeechError::PermissionDenied);
            }
            SFSpeechRecognizerAuthorizationStatus::NotDetermined => {
                let session_id = SpeechSession::begin();
                let owned = request.clone();
                let handler =
                    RcBlock::new(move |new_status: SFSpeechRecognizerAuthorizationStatus| {
                        if !session_id.is_current() {
                            return;
                        }
                        let req = owned.clone();
                        DispatchQueue::main().exec_async(move || {
                            if new_status == SFSpeechRecognizerAuthorizationStatus::Authorized {
                                begin_authorized_session_on_main(session_id, req);
                            } else {
                                fail_session_start(session_id, SpeechError::PermissionDenied);
                            }
                        });
                    });
                // SAFETY: system copies the authorization completion block.
                unsafe { SFSpeechRecognizer::requestAuthorization(&handler) };
                return Ok(());
            }
            SFSpeechRecognizerAuthorizationStatus::Authorized => {}
            _ => return Err(SpeechError::Unsupported),
        }

        let owned = request.clone();
        let session_id = SpeechSession::begin();
        DispatchQueue::main()
            .exec_async(move || begin_authorized_session_on_main(session_id, owned));
        Ok(())
    }

    fn stop(&self) -> Result<(), SpeechError> {
        let Some(id) = SpeechSession::current() else {
            return Ok(());
        };
        DispatchQueue::main().exec_async(move || {
            let mut active = lock_active();
            if let Some(session) = active.as_mut().filter(|s| s.id == id) {
                stop_audio_capture_on_main(session);
            } else {
                // Stop during authorization must not turn into a later start.
                drop(active);
                id.publish(SpeechEvent::Ended);
            }
        });
        Ok(())
    }

    fn cancel(&self) {
        DispatchQueue::main().exec_async(cancel_obsolete_capture_on_main);
    }
}
