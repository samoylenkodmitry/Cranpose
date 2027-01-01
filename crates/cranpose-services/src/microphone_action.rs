//! Scope a user-initiated microphone action to its original control.

use std::rc::Rc;

use cranpose_core::{
    CollectEvents, DisposableEffect, MutableState, mutableStateOf, rememberKeyed,
    rememberUpdatedState,
};

use crate::{
    LifecycleState, MicrophonePermission, current_lifecycle_state, microphone_permission,
    open_microphone_settings, rememberLifecycleEvents, rememberMicrophonePermissionEvents,
    request_microphone_permission,
};

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    Idle,
    Asking,
    GrantedWhilePaused,
}

/// A button action from [`rememberMicrophoneAction`].
#[derive(Clone, Copy, PartialEq)]
pub struct MicrophoneAction {
    phase: MutableState<Phase>,
    run: MutableState<Rc<dyn Fn()>>,
}

impl MicrophoneAction {
    /// Whether this control awaits an answer or the return of the foreground.
    pub fn pending(self) -> bool {
        self.phase.get() != Phase::Idle
    }

    /// Forgets the action. The platform may still deliver its permission answer.
    pub fn cancel(self) {
        self.phase.set(Phase::Idle);
    }

    /// Runs an allowed action or asks for permission once. A blocked microphone
    /// opens system settings. Returning from settings requires a new launch.
    pub fn launch(self) {
        if self.phase.get_non_reactive() != Phase::Idle
            || matches!(
                current_lifecycle_state(),
                LifecycleState::Paused | LifecycleState::Stopped | LifecycleState::Destroyed
            )
        {
            return;
        }
        match microphone_permission() {
            MicrophonePermission::Granted => (self.run.get_non_reactive())(),
            MicrophonePermission::Blocked => open_microphone_settings(),
            MicrophonePermission::Denied | MicrophonePermission::NotAsked => {
                self.phase.set(Phase::Asking);
                request_microphone_permission();
            }
        }
    }

    fn answer(self, answer: MicrophonePermission) {
        if self.phase.get_non_reactive() == Phase::Idle {
            return;
        }
        if answer != MicrophonePermission::Granted {
            self.cancel();
            return;
        }
        match current_lifecycle_state() {
            LifecycleState::Resumed => {
                self.cancel();
                if microphone_permission() == MicrophonePermission::Granted {
                    (self.run.get_non_reactive())();
                }
            }
            LifecycleState::Paused => self.phase.set(Phase::GrantedWhilePaused),
            _ => self.cancel(),
        }
    }
}

/// Remembers one explicit microphone action per control. Changing `key` or
/// leaving the composition abandons an unanswered request. A prompt can pause
/// the host. A grant then runs once on resume. Stopping the host abandons it.
///
/// Read [`crate::rememberMicrophonePermission`] to label the control and
/// [`MicrophoneAction::pending`] to offer cancellation.
#[cranpose_macros::composable(no_skip)]
pub fn rememberMicrophoneAction(
    key: impl PartialEq + 'static,
    on_granted: impl Fn() + 'static,
) -> MicrophoneAction {
    let phase = rememberKeyed(key, |_| mutableStateOf(Phase::Idle));
    let run = rememberUpdatedState::<Rc<dyn Fn()>>(Rc::new(on_granted));
    let action = MicrophoneAction { phase, run };
    CollectEvents(rememberMicrophonePermissionEvents(), phase, move |answer| {
        action.answer(answer);
    });
    CollectEvents(rememberLifecycleEvents(), phase, move |event| {
        match event.to {
            LifecycleState::Stopped | LifecycleState::Destroyed => action.cancel(),
            LifecycleState::Resumed if phase.get_non_reactive() == Phase::GrantedWhilePaused => {
                action.answer(microphone_permission());
            }
            _ => {}
        }
    });
    DisposableEffect(phase, move |scope| {
        scope.on_dispose(move || action.cancel())
    });
    action
}
