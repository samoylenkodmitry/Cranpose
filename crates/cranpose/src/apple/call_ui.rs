#![expect(
    unsafe_code,
    reason = "Objective-C FFI into Apple CallKit (CXProvider / CXCallController)"
)]

//! Native incoming and active call screen on iOS and macOS through Apple
//! CallKit (`CXProvider`, `CXCallController`, `CXCallUpdate`), behind
//! `cranpose_services::call_ui` and `cranpose`'s `call-ui` feature.

use std::sync::{Arc, Mutex, OnceLock};

use block2::RcBlock;
use cranpose_core::collections::map::{HashMap, HashSet};
use cranpose_services::{
    CallMuteState, CallUiBackend, CallUiDescriptor, CallUiEndReason, CallUiError, CallUiEvent,
    CallUiMedia, publish_call_ui_event, set_platform_call_ui,
};
use dispatch2::DispatchQueue;
use objc2::{AnyThread, MainThreadOnly, define_class, rc::Retained, runtime::ProtocolObject};
use objc2_call_kit::{
    CXAnswerCallAction, CXCallController, CXCallEndedReason, CXCallUpdate, CXEndCallAction,
    CXHandle, CXHandleType, CXProvider, CXProviderConfiguration, CXProviderDelegate,
    CXSetHeldCallAction, CXSetMutedCallAction, CXStartCallAction, CXTransaction,
};
use objc2_foundation::{
    MainThreadMarker, NSDate, NSError, NSNumber, NSObject, NSObjectProtocol, NSSet, NSString,
    NSUUID,
};

use crate::capabilities::Backend;

#[doc(hidden)]
pub const CALL_UI: Backend = Backend::new(|_| {
    set_platform_call_ui(Some(Arc::new(AppleCallUi)));
});

#[derive(Default)]
struct CallRegistry {
    uuid_by_id: HashMap<u64, String>,
    id_by_uuid: HashMap<String, u64>,
    ringing_incoming: HashSet<u64>,
}

static REGISTRY: OnceLock<Mutex<CallRegistry>> = OnceLock::new();

fn registry() -> &'static Mutex<CallRegistry> {
    REGISTRY.get_or_init(|| Mutex::new(CallRegistry::default()))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CallDirection {
    Incoming,
    Outgoing,
}

fn uuid_for_call(call_id: u64, direction: CallDirection) -> Retained<NSUUID> {
    let mut guard = registry()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(existing) = guard.uuid_by_id.get(&call_id) {
        let ns = NSString::from_str(existing);
        if let Some(parsed) = NSUUID::initWithUUIDString(NSUUID::alloc(), &ns) {
            if direction == CallDirection::Incoming {
                guard.ringing_incoming.insert(call_id);
            }
            return parsed;
        }
    }
    let uuid = NSUUID::UUID();
    let key = uuid.UUIDString().to_string();
    guard.uuid_by_id.insert(call_id, key.clone());
    guard.id_by_uuid.insert(key, call_id);
    if direction == CallDirection::Incoming {
        guard.ringing_incoming.insert(call_id);
    }
    uuid
}

fn lookup_uuid(call_id: u64) -> Option<Retained<NSUUID>> {
    let key = registry()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .uuid_by_id
        .get(&call_id)
        .cloned()?;
    let ns = NSString::from_str(&key);
    NSUUID::initWithUUIDString(NSUUID::alloc(), &ns)
}

fn lookup_call_id(uuid: &NSUUID) -> Option<u64> {
    let key = uuid.UUIDString().to_string();
    registry()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .id_by_uuid
        .get(&key)
        .copied()
}

fn remove_call(call_id: u64) -> Option<Retained<NSUUID>> {
    let mut guard = registry()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    guard.ringing_incoming.remove(&call_id);
    let key = guard.uuid_by_id.remove(&call_id)?;
    guard.id_by_uuid.remove(&key);
    let ns = NSString::from_str(&key);
    NSUUID::initWithUUIDString(NSUUID::alloc(), &ns)
}

fn clear_ringing(call_id: u64) -> bool {
    registry()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .ringing_incoming
        .remove(&call_id)
}

fn map_end_reason(reason: CallUiEndReason) -> CXCallEndedReason {
    match reason {
        CallUiEndReason::RemoteEnded | CallUiEndReason::LocalEnded => {
            CXCallEndedReason::RemoteEnded
        }
        CallUiEndReason::Failed => CXCallEndedReason::Failed,
        CallUiEndReason::Unanswered => CXCallEndedReason::Unanswered,
        CallUiEndReason::AnsweredElsewhere => CXCallEndedReason::AnsweredElsewhere,
        CallUiEndReason::DeclinedElsewhere => CXCallEndedReason::DeclinedElsewhere,
    }
}

struct DelegateIvars;

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = DelegateIvars]
    struct CallUiDelegate;

    unsafe impl NSObjectProtocol for CallUiDelegate {}

    unsafe impl CXProviderDelegate for CallUiDelegate {
        #[unsafe(method(providerDidReset:))]
        fn provider_did_reset(&self, _provider: &CXProvider) {
            let mut guard = registry()
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let ids: Vec<u64> = guard.uuid_by_id.keys().copied().collect();
            guard.uuid_by_id.clear();
            guard.id_by_uuid.clear();
            guard.ringing_incoming.clear();
            drop(guard);
            for call_id in ids {
                publish_call_ui_event(CallUiEvent::End(call_id));
            }
        }

        #[unsafe(method(provider:performAnswerCallAction:))]
        fn perform_answer(&self, _provider: &CXProvider, action: &CXAnswerCallAction) {
            // SAFETY: CallKit passes a valid CXAnswerCallAction on its queue.
            unsafe {
                let uuid = action.callUUID();
                if let Some(call_id) = lookup_call_id(&uuid) {
                    clear_ringing(call_id);
                    publish_call_ui_event(CallUiEvent::Answer(call_id));
                }
                action.fulfill();
            }
        }

        #[unsafe(method(provider:performEndCallAction:))]
        fn perform_end(&self, _provider: &CXProvider, action: &CXEndCallAction) {
            // SAFETY: CallKit passes a valid CXEndCallAction on its queue.
            unsafe {
                let uuid = action.callUUID();
                if let Some(call_id) = lookup_call_id(&uuid) {
                    let was_ringing = clear_ringing(call_id);
                    let _ = remove_call(call_id);
                    let event = if was_ringing {
                        CallUiEvent::Decline(call_id)
                    } else {
                        CallUiEvent::End(call_id)
                    };
                    publish_call_ui_event(event);
                }
                action.fulfill();
            }
        }

        #[unsafe(method(provider:performStartCallAction:))]
        fn perform_start(&self, _provider: &CXProvider, action: &CXStartCallAction) {
            // SAFETY: CallKit passes a valid CXStartCallAction on its queue.
            unsafe {
                action.fulfill();
            }
        }

        #[unsafe(method(provider:performSetMutedCallAction:))]
        fn perform_set_muted(&self, _provider: &CXProvider, action: &CXSetMutedCallAction) {
            // SAFETY: CallKit passes a valid CXSetMutedCallAction on its queue.
            unsafe {
                let uuid = action.callUUID();
                let muted = action.isMuted();
                if let Some(call_id) = lookup_call_id(&uuid) {
                    publish_call_ui_event(CallUiEvent::SetMuted { call_id, muted });
                }
                action.fulfill();
            }
        }

        #[unsafe(method(provider:performSetHeldCallAction:))]
        fn perform_set_held(&self, _provider: &CXProvider, action: &CXSetHeldCallAction) {
            // SAFETY: CallKit passes a valid CXSetHeldCallAction on its queue.
            unsafe {
                let uuid = action.callUUID();
                let held = action.isOnHold();
                if let Some(call_id) = lookup_call_id(&uuid) {
                    publish_call_ui_event(CallUiEvent::SetHeld { call_id, held });
                }
                action.fulfill();
            }
        }
    }
);

impl CallUiDelegate {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = mtm.alloc().set_ivars(DelegateIvars);
        // SAFETY: `NSObject` has a trivial designated `init`.
        unsafe { objc2::msg_send![super(this), init] }
    }
}

struct CallKitRuntime {
    provider: Retained<CXProvider>,
    controller: Retained<CXCallController>,
    _delegate: Retained<CallUiDelegate>,
}

// SAFETY: `CallKitRuntime` is created and accessed exclusively on the Apple
// main dispatch queue (`MainThreadMarker::new()`).
unsafe impl Send for CallKitRuntime {}

static CALLKIT_RUNTIME: OnceLock<Mutex<Option<CallKitRuntime>>> = OnceLock::new();

fn with_callkit_on_main(work: impl FnOnce(&CallKitRuntime) + Send + 'static) {
    DispatchQueue::main().exec_async(move || {
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        let slot = CALLKIT_RUNTIME.get_or_init(|| Mutex::new(None));
        let mut guard = slot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let runtime = guard.get_or_insert_with(|| init_runtime(mtm));
        work(runtime);
    });
}

fn init_runtime(mtm: MainThreadMarker) -> CallKitRuntime {
    // SAFETY: constructing CallKit configuration, provider, and controller on main thread.
    unsafe {
        let config = CXProviderConfiguration::new();
        config.setSupportsVideo(true);
        config.setMaximumCallsPerCallGroup(1);
        config.setMaximumCallGroups(2);
        let generic = NSNumber::new_isize(CXHandleType::Generic.0);
        let phone = NSNumber::new_isize(CXHandleType::PhoneNumber.0);
        let handle_types = NSSet::from_retained_slice(&[generic, phone]);
        config.setSupportedHandleTypes(&handle_types);

        let provider = CXProvider::initWithConfiguration(CXProvider::alloc(), &config);
        let delegate = CallUiDelegate::new(mtm);
        let proto = ProtocolObject::from_ref(&*delegate);
        provider.setDelegate_queue(Some(proto), None);
        let controller = CXCallController::new();
        CallKitRuntime {
            provider,
            controller,
            _delegate: delegate,
        }
    }
}

fn make_handle(call: &CallUiDescriptor) -> Retained<CXHandle> {
    let raw = if call.handle.trim().is_empty() {
        call.display_name.as_str()
    } else {
        call.handle.as_str()
    };
    let kind = if raw.starts_with('+') && raw[1..].chars().all(|c| c.is_ascii_digit() || c == ' ') {
        CXHandleType::PhoneNumber
    } else {
        CXHandleType::Generic
    };
    let value = NSString::from_str(raw);
    // SAFETY: valid CXHandleType and NSString.
    unsafe { CXHandle::initWithType_value(CXHandle::alloc(), kind, &value) }
}

fn log_completion_block(op: &'static str) -> RcBlock<dyn Fn(*mut NSError)> {
    RcBlock::new(move |err: *mut NSError| {
        if !err.is_null() {
            // SAFETY: CallKit guarantees non-null NSError pointers are valid for the callback.
            let desc = unsafe { (&*err).localizedDescription().to_string() };
            log::warn!("cranpose call_ui {op} failed: {desc}");
        }
    })
}

struct AppleCallUi;

impl CallUiBackend for AppleCallUi {
    fn report_incoming_call(&self, call: &CallUiDescriptor) -> Result<(), CallUiError> {
        let owned = call.clone();
        with_callkit_on_main(move |rt| {
            let uuid = uuid_for_call(owned.call_id, CallDirection::Incoming);
            let handle = make_handle(&owned);
            let name = NSString::from_str(&owned.display_name);
            let completion = log_completion_block("reportNewIncomingCall");
            // SAFETY: valid CallKit objects on main thread.
            unsafe {
                let update = CXCallUpdate::new();
                update.setRemoteHandle(Some(&handle));
                update.setLocalizedCallerName(Some(&name));
                update.setHasVideo(owned.media == CallUiMedia::Video);
                update.setSupportsHolding(true);
                update.setSupportsGrouping(false);
                update.setSupportsUngrouping(false);
                update.setSupportsDTMF(false);
                rt.provider.reportNewIncomingCallWithUUID_update_completion(
                    &uuid,
                    &update,
                    &completion,
                );
            }
        });
        Ok(())
    }

    fn report_outgoing_call(&self, call: &CallUiDescriptor) -> Result<(), CallUiError> {
        let owned = call.clone();
        with_callkit_on_main(move |rt| {
            let uuid = uuid_for_call(owned.call_id, CallDirection::Outgoing);
            let handle = make_handle(&owned);
            let name = NSString::from_str(&owned.display_name);
            let completion = log_completion_block("requestStartCall");
            // SAFETY: valid CallKit objects on main thread.
            unsafe {
                let action = CXStartCallAction::initWithCallUUID_handle(
                    CXStartCallAction::alloc(),
                    &uuid,
                    &handle,
                );
                action.setVideo(owned.media == CallUiMedia::Video);
                action.setContactIdentifier(Some(&name));
                let txn = CXTransaction::initWithAction(CXTransaction::alloc(), &action);
                rt.controller
                    .requestTransaction_completion(&txn, &completion);
            }
        });
        Ok(())
    }

    fn report_call_connected(&self, call_id: u64) -> Result<(), CallUiError> {
        with_callkit_on_main(move |rt| {
            clear_ringing(call_id);
            let Some(uuid) = lookup_uuid(call_id) else {
                return;
            };
            // SAFETY: valid UUID and current NSDate on main thread.
            unsafe {
                let now = NSDate::now();
                rt.provider
                    .reportOutgoingCallWithUUID_connectedAtDate(&uuid, Some(&now));
            }
        });
        Ok(())
    }

    fn report_call_ended(&self, call_id: u64, reason: CallUiEndReason) -> Result<(), CallUiError> {
        with_callkit_on_main(move |rt| {
            let Some(uuid) = remove_call(call_id) else {
                return;
            };
            // SAFETY: valid UUID on main thread.
            unsafe {
                if reason == CallUiEndReason::LocalEnded {
                    let action = CXEndCallAction::initWithCallUUID(CXEndCallAction::alloc(), &uuid);
                    let txn = CXTransaction::initWithAction(CXTransaction::alloc(), &action);
                    let completion = log_completion_block("requestEndCall");
                    rt.controller
                        .requestTransaction_completion(&txn, &completion);
                } else {
                    let now = NSDate::now();
                    rt.provider.reportCallWithUUID_endedAtDate_reason(
                        &uuid,
                        Some(&now),
                        map_end_reason(reason),
                    );
                }
            }
        });
        Ok(())
    }

    fn set_call_muted(&self, call_id: u64, state: CallMuteState) -> Result<(), CallUiError> {
        with_callkit_on_main(move |rt| {
            let Some(uuid) = lookup_uuid(call_id) else {
                return;
            };
            // SAFETY: valid UUID on main thread.
            unsafe {
                let action = CXSetMutedCallAction::initWithCallUUID_muted(
                    CXSetMutedCallAction::alloc(),
                    &uuid,
                    state.is_muted(),
                );
                let txn = CXTransaction::initWithAction(CXTransaction::alloc(), &action);
                let completion = log_completion_block("requestSetMuted");
                rt.controller
                    .requestTransaction_completion(&txn, &completion);
            }
        });
        Ok(())
    }
}
