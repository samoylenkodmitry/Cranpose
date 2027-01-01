//! Speech-to-text dictation on Windows through WinRT
//! `Windows.Media.SpeechRecognition.SpeechRecognizer` continuous recognition
//! sessions, compiled only when `cranpose`'s `speech` feature is enabled.

use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use cranpose_services::{
    SpeechAvailability, SpeechBackend, SpeechError, SpeechEvent, SpeechPartialMode, SpeechRequest,
    SpeechSession, set_platform_speech,
};
use windows::{
    Foundation::TypedEventHandler,
    Globalization::Language,
    Media::SpeechRecognition::{
        SpeechContinuousRecognitionCompletedEventArgs,
        SpeechContinuousRecognitionResultGeneratedEventArgs, SpeechContinuousRecognitionSession,
        SpeechRecognitionHypothesisGeneratedEventArgs, SpeechRecognitionResultStatus,
        SpeechRecognizer,
    },
    core::{HSTRING, Ref},
};

struct ActiveSession {
    id: SpeechSession,
    recognizer: SpeechRecognizer,
    session: SpeechContinuousRecognitionSession,
    hypothesis_token: Option<i64>,
    result_token: i64,
    completed_token: i64,
}

static ACTIVE: OnceLock<Mutex<Option<ActiveSession>>> = OnceLock::new();

fn lock_active() -> std::sync::MutexGuard<'static, Option<ActiveSession>> {
    ACTIVE
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

fn cancel_and_close(session: ActiveSession) {
    if let Some(token) = session.hypothesis_token {
        let _ = session.recognizer.RemoveHypothesisGenerated(token);
    }
    let _ = session.session.RemoveResultGenerated(session.result_token);
    let _ = session.session.RemoveCompleted(session.completed_token);
    if let Ok(action) = session.session.CancelAsync() {
        let _ = action.join();
    }
    let _ = session.recognizer.Close();
}

fn map_status_error(status: SpeechRecognitionResultStatus) -> Option<SpeechError> {
    match status {
        SpeechRecognitionResultStatus::Success | SpeechRecognitionResultStatus::UserCanceled => {
            None
        }
        SpeechRecognitionResultStatus::TimeoutExceeded
        | SpeechRecognitionResultStatus::PauseLimitExceeded => Some(SpeechError::NoSpeech),
        SpeechRecognitionResultStatus::NetworkFailure => Some(SpeechError::Network),
        SpeechRecognitionResultStatus::MicrophoneUnavailable
        | SpeechRecognitionResultStatus::AudioQualityFailure => Some(SpeechError::Audio),
        SpeechRecognitionResultStatus::TopicLanguageNotSupported => Some(SpeechError::Unsupported),
        other => Some(SpeechError::Failed(format!(
            "Windows speech recognition status {}",
            other.0
        ))),
    }
}

fn map_win_error(error: windows::core::Error) -> SpeechError {
    // 0x80045509 = SPERR_SPEECH_PRIVACY_POLICY_NOT_ACCEPTED; E_ACCESSDENIED = 0x80070005.
    let code = error.code().0.cast_unsigned();
    if code == 0x8007_0005 || code == 0x8004_5509 {
        return SpeechError::PermissionDenied;
    }
    SpeechError::Failed(error.to_string())
}

fn create_and_compile_recognizer(locale: Option<&str>) -> Result<SpeechRecognizer, SpeechError> {
    let recognizer = match locale {
        Some(tag) if !tag.is_empty() => Language::CreateLanguage(&HSTRING::from(tag))
            .and_then(|language| SpeechRecognizer::Create(&language)),
        _ => SpeechRecognizer::new(),
    }
    .map_err(map_win_error)?;

    let compiled = recognizer
        .CompileConstraintsAsync()
        .and_then(|op| op.join())
        .map_err(|err| {
            let _ = recognizer.Close();
            map_win_error(err)
        })?;
    if let Ok(status) = compiled.Status()
        && let Some(err) = map_status_error(status)
    {
        let _ = recognizer.Close();
        return Err(err);
    }
    Ok(recognizer)
}

fn subscribe_hypothesis(
    recognizer: &SpeechRecognizer,
    partial_mode: SpeechPartialMode,
    session_id: SpeechSession,
) -> Option<i64> {
    if !partial_mode.reports_partial() {
        return None;
    }
    recognizer
        .HypothesisGenerated(&TypedEventHandler::new(
            move |_, args: Ref<SpeechRecognitionHypothesisGeneratedEventArgs>| {
                if let Some(text) = args
                    .as_ref()
                    .and_then(|a| a.Hypothesis().ok())
                    .and_then(|h| h.Text().ok())
                {
                    let trimmed = text.to_string();
                    let trimmed = trimmed.trim();
                    if !trimmed.is_empty() {
                        session_id.publish(SpeechEvent::PartialTranscript(trimmed.to_owned()));
                    }
                }
                Ok(())
            },
        ))
        .ok()
}

fn subscribe_session_events(
    session: &SpeechContinuousRecognitionSession,
    session_id: SpeechSession,
) -> Result<(i64, i64), SpeechError> {
    let result_token = session
        .ResultGenerated(&TypedEventHandler::new(
            move |_, args: Ref<SpeechContinuousRecognitionResultGeneratedEventArgs>| {
                if let Some(text) = args
                    .as_ref()
                    .and_then(|a| a.Result().ok())
                    .and_then(|r| r.Text().ok())
                {
                    let trimmed = text.to_string();
                    let trimmed = trimmed.trim();
                    if !trimmed.is_empty() {
                        session_id.publish(SpeechEvent::FinalTranscript(trimmed.to_owned()));
                    }
                }
                Ok(())
            },
        ))
        .map_err(map_win_error)?;

    let completed_token = session
        .Completed(&TypedEventHandler::new(
            move |_, args: Ref<SpeechContinuousRecognitionCompletedEventArgs>| {
                let status_err = args
                    .as_ref()
                    .and_then(|a| a.Status().ok())
                    .and_then(map_status_error);
                complete_session_by_id(session_id, status_err);
                Ok(())
            },
        ))
        .map_err(|err| {
            let _ = session.RemoveResultGenerated(result_token);
            map_win_error(err)
        })?;

    Ok((result_token, completed_token))
}

fn complete_session_by_id(session_id: SpeechSession, status_err: Option<SpeechError>) {
    let taken = {
        let mut guard = lock_active();
        if guard.as_ref().is_some_and(|s| s.id == session_id) {
            guard.take()
        } else {
            None
        }
    };
    let Some(active) = taken else {
        return;
    };
    if let Some(token) = active.hypothesis_token {
        let _ = active.recognizer.RemoveHypothesisGenerated(token);
    }
    let _ = active.session.RemoveResultGenerated(active.result_token);
    let _ = active.session.RemoveCompleted(active.completed_token);
    let _ = active.recognizer.Close();
    if let Some(err) = status_err {
        session_id.publish(SpeechEvent::Error(err));
    }
    session_id.publish(SpeechEvent::Ended);
}

fn open_session(
    session_id: SpeechSession,
    request: &SpeechRequest,
) -> Result<ActiveSession, SpeechError> {
    let recognizer = create_and_compile_recognizer(request.locale.as_deref())?;
    let session = recognizer.ContinuousRecognitionSession().map_err(|err| {
        let _ = recognizer.Close();
        map_win_error(err)
    })?;
    let hypothesis_token = subscribe_hypothesis(&recognizer, request.partial_results, session_id);
    let (result_token, completed_token) = subscribe_session_events(&session, session_id)
        .inspect_err(|_| {
            if let Some(token) = hypothesis_token {
                let _ = recognizer.RemoveHypothesisGenerated(token);
            }
            let _ = recognizer.Close();
        })?;

    let active = ActiveSession {
        id: session_id,
        recognizer,
        session,
        hypothesis_token,
        result_token,
        completed_token,
    };
    Ok(active)
}

fn cancel_obsolete_capture() {
    let previous = lock_active().take_if(|active| !active.id.is_current());
    if let Some(previous) = previous {
        cancel_and_close(previous);
    }
}

fn start_on_worker(id: SpeechSession, request: SpeechRequest) {
    cancel_obsolete_capture();
    if !id.is_current() {
        return;
    }
    let active = match open_session(id, &request) {
        Ok(active) => active,
        Err(error) => {
            id.publish(SpeechEvent::Error(error));
            id.publish(SpeechEvent::Ended);
            return;
        }
    };
    let session = active.session.clone();
    // Compilation can outlive the search. Register before StartAsync so
    // cancellation and immediate completion can find the right recognizer.
    {
        let mut slot = lock_active();
        if !id.is_current() {
            drop(slot);
            cancel_and_close(active);
            return;
        }
        *slot = Some(active);
    }
    match session.StartAsync().and_then(|op| op.join()) {
        Ok(()) => id.publish(SpeechEvent::Started),
        Err(error) => complete_session_by_id(id, Some(map_win_error(error))),
    }
}

struct WindowsSpeech;

impl SpeechBackend for WindowsSpeech {
    fn availability(&self) -> SpeechAvailability {
        match SpeechRecognizer::new() {
            Ok(recognizer) => {
                let _ = recognizer.Close();
                SpeechAvailability::Available
            }
            Err(_) => SpeechAvailability::Unsupported,
        }
    }

    fn start(&self, request: &SpeechRequest) -> Result<(), SpeechError> {
        let owned = request.clone();
        let id = SpeechSession::begin();
        std::thread::Builder::new()
            .name("cranpose-speech-start".into())
            .spawn(move || start_on_worker(id, owned))
            .inspect_err(|_| id.discard())
            .map_err(|err| SpeechError::Failed(err.to_string()))?;
        Ok(())
    }

    fn stop(&self) -> Result<(), SpeechError> {
        let Some(id) = SpeechSession::current() else {
            return Ok(());
        };
        std::thread::Builder::new()
            .name("cranpose-speech-stop".into())
            .spawn(move || {
                let session = lock_active()
                    .as_ref()
                    .filter(|active| active.id == id)
                    .map(|active| active.session.clone());
                let Some(session) = session else {
                    // Stop before compilation completes must also finish the UI request.
                    id.publish(SpeechEvent::Ended);
                    cancel_obsolete_capture();
                    return;
                };
                if let Err(error) = session.StopAsync().and_then(|op| op.join()) {
                    complete_session_by_id(id, Some(map_win_error(error)));
                }
            })
            .map_err(|err| SpeechError::Failed(err.to_string()))?;
        Ok(())
    }

    fn cancel(&self) {
        let _ = std::thread::Builder::new()
            .name("cranpose-speech-cancel".into())
            .spawn(cancel_obsolete_capture);
    }
}

pub(crate) fn register() {
    set_platform_speech(Some(Arc::new(WindowsSpeech)));
}
