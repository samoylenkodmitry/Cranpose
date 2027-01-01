use std::sync::{Arc, Mutex};

use crate::{
    Composition, MemoryApplier, location_key,
    registry::test_service_guard,
    speech::{
        SpeechAvailability, SpeechBackend, SpeechError, SpeechEvent, SpeechOnDevicePreference,
        SpeechPartialMode, SpeechRequest, cancel_speech_recognition, clear_platform_speech,
        drain_speech_events, observe_speech_events, publish_speech_event, rememberSpeechEvents,
        set_platform_speech, speech_availability, speech_supported, start_speech_recognition,
        stop_speech_recognition,
    },
};

#[derive(Default)]
struct RecordingSpeechBackend {
    availability: SpeechAvailability,
    started: Mutex<Vec<SpeechRequest>>,
    stops: Mutex<usize>,
    cancels: Mutex<usize>,
}

impl SpeechBackend for RecordingSpeechBackend {
    fn availability(&self) -> SpeechAvailability {
        self.availability
    }

    fn start(&self, request: &SpeechRequest) -> Result<(), SpeechError> {
        self.started.lock().expect("lock").push(request.clone());
        publish_speech_event(SpeechEvent::Started);
        Ok(())
    }

    fn stop(&self) -> Result<(), SpeechError> {
        *self.stops.lock().expect("lock") += 1;
        publish_speech_event(SpeechEvent::Ended);
        Ok(())
    }

    fn cancel(&self) {
        *self.cancels.lock().expect("lock") += 1;
        publish_speech_event(SpeechEvent::Ended);
    }
}

#[test]
fn unsupported_when_no_backend_installed() {
    let _guard = test_service_guard();
    clear_platform_speech();

    assert_eq!(speech_availability(), SpeechAvailability::Unsupported);
    assert!(!speech_supported());
    assert_eq!(
        start_speech_recognition(&SpeechRequest::new()),
        Err(SpeechError::Unsupported)
    );
    assert_eq!(stop_speech_recognition(), Err(SpeechError::Unsupported));
    cancel_speech_recognition();
}

#[test]
fn start_stop_cancel_and_event_delivery_round_trip() {
    let _guard = test_service_guard();
    let backend = Arc::new(RecordingSpeechBackend {
        availability: SpeechAvailability::Available,
        ..RecordingSpeechBackend::default()
    });
    set_platform_speech(Some(Arc::clone(&backend) as _));

    assert_eq!(speech_availability(), SpeechAvailability::Available);
    assert!(speech_supported());

    let seen = Arc::new(Mutex::new(Vec::new()));
    let seen_cb = Arc::clone(&seen);
    let _obs = observe_speech_events(move |ev| seen_cb.lock().expect("lock").push(ev));

    let req = SpeechRequest::new()
        .with_locale("  en-US ")
        .with_partial_results(SpeechPartialMode::Enabled)
        .with_on_device(SpeechOnDevicePreference::RequireOnDevice)
        .with_prompt("Search chats");
    assert_eq!(req.locale.as_deref(), Some("en-US"));
    assert_eq!(req.prompt.as_deref(), Some("Search chats"));
    assert!(req.partial_results.reports_partial());

    start_speech_recognition(&req).expect("start");
    publish_speech_event(SpeechEvent::PartialTranscript("hello".to_owned()));
    publish_speech_event(SpeechEvent::FinalTranscript("hello world".to_owned()));
    stop_speech_recognition().expect("stop");
    cancel_speech_recognition();

    assert_eq!(backend.started.lock().expect("lock").len(), 1);
    assert_eq!(*backend.stops.lock().expect("lock"), 1);
    assert_eq!(*backend.cancels.lock().expect("lock"), 1);
    let events = seen.lock().expect("lock").clone();
    assert_eq!(
        events,
        vec![
            SpeechEvent::Started,
            SpeechEvent::PartialTranscript("hello".to_owned()),
            SpeechEvent::FinalTranscript("hello world".to_owned()),
            SpeechEvent::Ended,
            SpeechEvent::Ended,
        ]
    );
}

#[test]
fn buffered_events_replay_to_first_observer_and_clear_on_uninstall() {
    let _guard = test_service_guard();
    let backend = Arc::new(RecordingSpeechBackend {
        availability: SpeechAvailability::PermissionRequired,
        ..RecordingSpeechBackend::default()
    });
    set_platform_speech(Some(backend));
    assert!(speech_supported());
    assert!(!speech_availability().is_available());

    publish_speech_event(SpeechEvent::PartialTranscript("saved".to_owned()));
    publish_speech_event(SpeechEvent::Error(SpeechError::NoSpeech));

    let replayed = Arc::new(Mutex::new(Vec::new()));
    let replayed_cb = Arc::clone(&replayed);
    let obs = observe_speech_events(move |ev| replayed_cb.lock().expect("lock").push(ev));
    let events = replayed.lock().expect("lock").clone();
    assert_eq!(
        events,
        vec![
            SpeechEvent::PartialTranscript("saved".to_owned()),
            SpeechEvent::Error(SpeechError::NoSpeech),
        ]
    );
    assert!(drain_speech_events().is_empty());
    drop(obs);

    publish_speech_event(SpeechEvent::FinalTranscript("queued".to_owned()));
    clear_platform_speech();
    assert!(drain_speech_events().is_empty());
}

#[test]
fn remember_speech_events_receives_stream_in_composition() {
    use std::{
        cell::RefCell,
        future::Future,
        pin::pin,
        rc::Rc,
        task::{Context, Poll, Waker},
    };

    let _guard = test_service_guard();
    let backend = Arc::new(RecordingSpeechBackend {
        availability: SpeechAvailability::Available,
        ..RecordingSpeechBackend::default()
    });
    set_platform_speech(Some(backend));

    let stream_slot = Rc::new(RefCell::new(None));
    let stream_capture = Rc::clone(&stream_slot);
    let mut composition = Composition::new(MemoryApplier::new());
    composition
        .render(location_key(file!(), line!(), column!()), move || {
            *stream_capture.borrow_mut() = Some(rememberSpeechEvents());
        })
        .expect("render");

    let events = stream_slot.borrow().clone().expect("stream remembered");
    publish_speech_event(SpeechEvent::FinalTranscript("cranpose".to_owned()));
    composition.runtime_handle().drain_ui();
    let mut cx = Context::from_waker(Waker::noop());
    let mut next = pin!(events.next());
    let received = match next.as_mut().poll(&mut cx) {
        Poll::Ready(Some(event)) => Some(event),
        _ => None,
    };

    assert_eq!(
        received,
        Some(SpeechEvent::FinalTranscript("cranpose".to_owned()))
    );
}
