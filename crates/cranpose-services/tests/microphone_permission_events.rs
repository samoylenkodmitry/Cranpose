use std::{cell::RefCell, rc::Rc, sync::Arc};

use cranpose_core::{Composition, MemoryApplier, location_key};
use cranpose_services::{
    MicrophoneAccess, MicrophonePermission, publish_microphone_permission,
    rememberMicrophonePermissionEvents, request_microphone_permission,
    set_platform_microphone_access,
};

use crate::composition_support::{render_collector, serial};

struct Denied;

impl MicrophoneAccess for Denied {
    fn permission(&self) -> MicrophonePermission {
        MicrophonePermission::Denied
    }

    fn request(&self) {
        publish_microphone_permission();
    }

    fn open_settings(&self) {}
}

#[test]
fn every_prompt_answer_reaches_the_collector_even_when_permission_stays_denied() {
    let _guard = serial();
    set_platform_microphone_access(Some(Arc::new(Denied)));
    let mut composition = Composition::new(MemoryApplier::new());
    let seen = Rc::new(RefCell::new(Vec::new()));
    render_collector(
        &mut composition,
        location_key(file!(), line!(), column!()),
        rememberMicrophonePermissionEvents,
        |answer| format!("{answer:?}"),
        &seen,
    );
    let runtime = composition.runtime_handle();
    runtime.drain_ui();
    assert!(seen.borrow().is_empty());
    request_microphone_permission();
    request_microphone_permission();
    runtime.drain_ui();
    drop(composition);
    set_platform_microphone_access(None);
    runtime.drain_ui();
    assert_eq!(&*seen.borrow(), &["Denied", "Denied"]);
}

#[test]
fn the_prompt_can_pause_the_host_but_a_cancelled_control_never_starts_capture() {
    use std::{
        cell::Cell,
        sync::atomic::{AtomicBool, Ordering},
    };

    use cranpose_services::{
        LifecycleState, current_lifecycle_state, dispatch_lifecycle_state, rememberMicrophoneAction,
    };

    #[derive(Default)]
    struct Prompt(AtomicBool);

    impl MicrophoneAccess for Prompt {
        fn permission(&self) -> MicrophonePermission {
            if self.0.load(Ordering::Relaxed) {
                MicrophonePermission::Granted
            } else {
                MicrophonePermission::NotAsked
            }
        }
        fn request(&self) {}
        fn open_settings(&self) {}
    }

    let _guard = serial();
    let before = current_lifecycle_state();
    dispatch_lifecycle_state(LifecycleState::Resumed);
    let mic = Arc::new(Prompt::default());
    set_platform_microphone_access(Some(Arc::clone(&mic) as _));
    let mut composition = Composition::new(MemoryApplier::new());
    let control = Cell::new(None);
    let captures = Rc::new(Cell::new(0));
    composition
        .render(location_key(file!(), line!(), column!()), || {
            let count = Rc::clone(&captures);
            control.set(Some(rememberMicrophoneAction((), move || {
                count.set(count.get() + 1);
            })));
        })
        .expect("microphone control");
    let runtime = composition.runtime_handle();
    runtime.drain_ui();
    let action = control.get().expect("rendered action");
    action.launch();
    action.cancel();
    mic.0.store(true, Ordering::Relaxed);
    publish_microphone_permission();
    runtime.drain_ui();
    assert_eq!(captures.get(), 0);
    mic.0.store(false, Ordering::Relaxed);
    action.launch();
    dispatch_lifecycle_state(LifecycleState::Paused);
    mic.0.store(true, Ordering::Relaxed);
    publish_microphone_permission();
    runtime.drain_ui();
    assert_eq!(captures.get(), 0);
    dispatch_lifecycle_state(LifecycleState::Resumed);
    publish_microphone_permission();
    runtime.drain_ui();
    assert_eq!(captures.get(), 1);
    drop(composition);
    set_platform_microphone_access(None);
    dispatch_lifecycle_state(before);
}
