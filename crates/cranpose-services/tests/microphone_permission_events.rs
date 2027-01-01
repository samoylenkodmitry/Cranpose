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
