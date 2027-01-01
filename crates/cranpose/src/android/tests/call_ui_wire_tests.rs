use cranpose_services::{CallUiEndReason, CallUiEvent};

use super::{
    CallToggleFlag, END_ANSWERED_ELSEWHERE, END_DECLINED_ELSEWHERE, END_FAILED, END_LOCAL,
    END_REMOTE, END_UNANSWERED, EVENT_ANSWER, EVENT_DECLINE, EVENT_END, EVENT_SET_HELD,
    EVENT_SET_MUTED, decode_event, encode_end_reason,
};

#[test]
fn end_reason_encodes_every_variant() {
    assert_eq!(encode_end_reason(CallUiEndReason::RemoteEnded), END_REMOTE);
    assert_eq!(encode_end_reason(CallUiEndReason::LocalEnded), END_LOCAL);
    assert_eq!(encode_end_reason(CallUiEndReason::Failed), END_FAILED);
    assert_eq!(
        encode_end_reason(CallUiEndReason::Unanswered),
        END_UNANSWERED
    );
    assert_eq!(
        encode_end_reason(CallUiEndReason::AnsweredElsewhere),
        END_ANSWERED_ELSEWHERE
    );
    assert_eq!(
        encode_end_reason(CallUiEndReason::DeclinedElsewhere),
        END_DECLINED_ELSEWHERE
    );
}

#[test]
fn decode_event_maps_known_codes_and_rejects_invalid_input() {
    assert_eq!(
        decode_event(77, EVENT_ANSWER, CallToggleFlag::Off),
        Some(CallUiEvent::Answer(77))
    );
    assert_eq!(
        decode_event(77, EVENT_DECLINE, CallToggleFlag::Off),
        Some(CallUiEvent::Decline(77))
    );
    assert_eq!(
        decode_event(77, EVENT_END, CallToggleFlag::Off),
        Some(CallUiEvent::End(77))
    );
    assert_eq!(
        decode_event(77, EVENT_SET_MUTED, CallToggleFlag::from_jni(true)),
        Some(CallUiEvent::SetMuted {
            call_id: 77,
            muted: true
        })
    );
    assert_eq!(
        decode_event(77, EVENT_SET_HELD, CallToggleFlag::from_jni(false)),
        Some(CallUiEvent::SetHeld {
            call_id: 77,
            held: false
        })
    );
    assert_eq!(decode_event(0, EVENT_ANSWER, CallToggleFlag::Off), None);
    assert_eq!(decode_event(77, 99, CallToggleFlag::Off), None);
}
