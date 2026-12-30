use std::sync::{Arc, Mutex};

use crate::call_ui::{
    CallMuteState, CallUiBackend, CallUiDescriptor, CallUiEndReason, CallUiError, CallUiEvent,
    CallUiMedia, call_ui_supported, drain_call_ui_events, observe_call_ui_events,
    publish_call_ui_event, report_call_connected, report_call_ended, report_incoming_call,
    report_outgoing_call, set_call_ui_muted, set_platform_call_ui,
};

static TEST_LOCK: Mutex<()> = Mutex::new(());

#[derive(Default)]
struct RecordingCallUi {
    incoming: Mutex<Vec<CallUiDescriptor>>,
    outgoing: Mutex<Vec<CallUiDescriptor>>,
    connected: Mutex<Vec<u64>>,
    ended: Mutex<Vec<(u64, CallUiEndReason)>>,
    muted: Mutex<Vec<(u64, CallMuteState)>>,
}

impl CallUiBackend for RecordingCallUi {
    fn report_incoming_call(&self, call: &CallUiDescriptor) -> Result<(), CallUiError> {
        self.incoming.lock().unwrap().push(call.clone());
        Ok(())
    }

    fn report_outgoing_call(&self, call: &CallUiDescriptor) -> Result<(), CallUiError> {
        self.outgoing.lock().unwrap().push(call.clone());
        Ok(())
    }

    fn report_call_connected(&self, call_id: u64) -> Result<(), CallUiError> {
        self.connected.lock().unwrap().push(call_id);
        Ok(())
    }

    fn report_call_ended(&self, call_id: u64, reason: CallUiEndReason) -> Result<(), CallUiError> {
        self.ended.lock().unwrap().push((call_id, reason));
        Ok(())
    }

    fn set_call_muted(&self, call_id: u64, state: CallMuteState) -> Result<(), CallUiError> {
        self.muted.lock().unwrap().push((call_id, state));
        Ok(())
    }
}

struct BackendReset;
impl Drop for BackendReset {
    fn drop(&mut self) {
        set_platform_call_ui(None);
    }
}

#[test]
fn unsupported_without_backend_and_validates_descriptors() {
    let _lock = TEST_LOCK.lock().unwrap();
    let _reset = BackendReset;
    set_platform_call_ui(None);

    assert!(!call_ui_supported());
    let valid = CallUiDescriptor::audio(42, "Alice", "@alice");
    assert_eq!(report_incoming_call(&valid), Err(CallUiError::Unsupported));
    assert_eq!(report_outgoing_call(&valid), Err(CallUiError::Unsupported));
    assert_eq!(report_call_connected(42), Err(CallUiError::Unsupported));
    assert_eq!(
        report_call_ended(42, CallUiEndReason::LocalEnded),
        Err(CallUiError::Unsupported)
    );
    assert_eq!(
        set_call_ui_muted(42, CallMuteState::Muted),
        Err(CallUiError::Unsupported)
    );

    let empty_name = CallUiDescriptor::audio(42, "   ", "@alice");
    assert!(matches!(
        report_incoming_call(&empty_name),
        Err(CallUiError::InvalidDescriptor(_))
    ));
    let zero_id = CallUiDescriptor::video(0, "Alice", "@alice");
    assert!(matches!(
        report_outgoing_call(&zero_id),
        Err(CallUiError::InvalidDescriptor(_))
    ));
}

#[test]
fn reports_call_lifecycle_and_replays_pending_lock_screen_events() {
    let _lock = TEST_LOCK.lock().unwrap();
    let _reset = BackendReset;
    let backend = Arc::new(RecordingCallUi::default());
    set_platform_call_ui(Some(Arc::clone(&backend) as _));
    assert!(call_ui_supported());

    let incoming = CallUiDescriptor::video(1001, "Alice", "@alice");
    report_incoming_call(&incoming).expect("incoming report");
    report_call_connected(1001).expect("connected report");
    set_call_ui_muted(1001, CallMuteState::Muted).expect("mute report");
    report_call_ended(1001, CallUiEndReason::RemoteEnded).expect("ended report");

    let outgoing = CallUiDescriptor::audio(2002, "Bob", "+15551234567");
    report_outgoing_call(&outgoing).expect("outgoing report");

    assert_eq!(backend.incoming.lock().unwrap().len(), 1);
    assert_eq!(
        backend.incoming.lock().unwrap()[0].media,
        CallUiMedia::Video
    );
    assert_eq!(backend.outgoing.lock().unwrap().len(), 1);
    assert_eq!(*backend.connected.lock().unwrap(), vec![1001]);
    assert_eq!(
        *backend.muted.lock().unwrap(),
        vec![(1001, CallMuteState::Muted)]
    );
    assert_eq!(
        *backend.ended.lock().unwrap(),
        vec![(1001, CallUiEndReason::RemoteEnded)]
    );

    // Clear any stale buffered events, then publish before attaching observer
    // (simulates answering from lock screen while app wakes).
    let _ = drain_call_ui_events();
    publish_call_ui_event(CallUiEvent::Answer(1001));

    let received = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&received);
    let observer = observe_call_ui_events(move |ev| sink.lock().unwrap().push(ev));

    // Live events arrive immediately after replay.
    publish_call_ui_event(CallUiEvent::SetMuted {
        call_id: 1001,
        muted: true,
    });
    publish_call_ui_event(CallUiEvent::End(1001));
    drop(observer);

    assert_eq!(
        *received.lock().unwrap(),
        vec![
            CallUiEvent::Answer(1001),
            CallUiEvent::SetMuted {
                call_id: 1001,
                muted: true
            },
            CallUiEvent::End(1001),
        ]
    );
}
