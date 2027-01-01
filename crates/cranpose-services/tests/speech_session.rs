use std::sync::Arc;

use cranpose_services::{
    SpeechAvailability, SpeechBackend, SpeechError, SpeechEvent, SpeechRequest, SpeechSession,
    cancel_speech_recognition, clear_platform_speech, drain_speech_events, set_platform_speech,
    start_speech_recognition, stop_speech_recognition,
};

use crate::composition_support::serial;

struct DeferredSpeech;

impl SpeechBackend for DeferredSpeech {
    fn availability(&self) -> SpeechAvailability {
        SpeechAvailability::PermissionRequired
    }

    fn start(&self, _: &SpeechRequest) -> Result<(), SpeechError> {
        let _session = SpeechSession::begin();
        Ok(())
    }

    fn stop(&self) -> Result<(), SpeechError> {
        if let Some(session) = SpeechSession::current() {
            session.publish(SpeechEvent::FinalTranscript("current search".into()));
            session.publish(SpeechEvent::Ended);
        }
        Ok(())
    }

    fn cancel(&self) {
        assert!(SpeechSession::current().is_none());
    }
}

#[test]
fn closing_search_retires_permission_answers_and_results_before_the_next_request() {
    let _guard = serial();
    set_platform_speech(Some(Arc::new(DeferredSpeech)));
    let request = SpeechRequest::new();
    start_speech_recognition(&request).expect("first permission prompt");
    let first = SpeechSession::current().expect("pending request");
    cancel_speech_recognition();
    assert!(!first.is_current());

    start_speech_recognition(&request).expect("dictation");
    let second = SpeechSession::current().expect("second request");
    second.publish(SpeechEvent::PartialTranscript("discard".into()));
    cancel_speech_recognition();
    assert!(drain_speech_events().is_empty());

    start_speech_recognition(&request).expect("dictation after reopening search");
    let current = SpeechSession::current().expect("current request");
    first.publish(SpeechEvent::Started);
    second.publish(SpeechEvent::FinalTranscript("discard".into()));
    second.publish(SpeechEvent::Ended);
    first.discard();
    assert!(current.is_current());
    current.publish(SpeechEvent::Started);
    stop_speech_recognition().expect("graceful finish");
    current.publish(SpeechEvent::Error(SpeechError::NoSpeech));
    assert_eq!(
        drain_speech_events(),
        vec![
            SpeechEvent::Started,
            SpeechEvent::FinalTranscript("current search".into()),
            SpeechEvent::Ended,
        ]
    );
    assert!(!current.is_current());
    clear_platform_speech();
}
