//! Target-independent JNI wire codec for `CranposeCallUi`.

use cranpose_services::{CallUiEndReason, CallUiEvent};

pub(crate) const EVENT_ANSWER: i32 = 0;
pub(crate) const EVENT_DECLINE: i32 = 1;
pub(crate) const EVENT_END: i32 = 2;
pub(crate) const EVENT_SET_MUTED: i32 = 3;
pub(crate) const EVENT_SET_HELD: i32 = 4;

pub(crate) const END_REMOTE: i32 = 0;
pub(crate) const END_LOCAL: i32 = 1;
pub(crate) const END_FAILED: i32 = 2;
pub(crate) const END_UNANSWERED: i32 = 3;
pub(crate) const END_ANSWERED_ELSEWHERE: i32 = 4;
pub(crate) const END_DECLINED_ELSEWHERE: i32 = 5;

pub(crate) const fn encode_end_reason(reason: CallUiEndReason) -> i32 {
    match reason {
        CallUiEndReason::RemoteEnded => END_REMOTE,
        CallUiEndReason::LocalEnded => END_LOCAL,
        CallUiEndReason::Failed => END_FAILED,
        CallUiEndReason::Unanswered => END_UNANSWERED,
        CallUiEndReason::AnsweredElsewhere => END_ANSWERED_ELSEWHERE,
        CallUiEndReason::DeclinedElsewhere => END_DECLINED_ELSEWHERE,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum CallToggleFlag {
    Off,
    On,
}

impl CallToggleFlag {
    pub(crate) const fn from_jni(flag: bool) -> Self {
        if flag { Self::On } else { Self::Off }
    }

    const fn is_on(self) -> bool {
        matches!(self, Self::On)
    }
}

pub(crate) const fn decode_event(
    call_id: u64,
    kind: i32,
    flag: CallToggleFlag,
) -> Option<CallUiEvent> {
    if call_id == 0 {
        return None;
    }
    match kind {
        EVENT_ANSWER => Some(CallUiEvent::Answer(call_id)),
        EVENT_DECLINE => Some(CallUiEvent::Decline(call_id)),
        EVENT_END => Some(CallUiEvent::End(call_id)),
        EVENT_SET_MUTED => Some(CallUiEvent::SetMuted {
            call_id,
            muted: flag.is_on(),
        }),
        EVENT_SET_HELD => Some(CallUiEvent::SetHeld {
            call_id,
            held: flag.is_on(),
        }),
        _ => None,
    }
}

#[cfg(test)]
#[path = "tests/call_ui_wire_tests.rs"]
mod tests;
