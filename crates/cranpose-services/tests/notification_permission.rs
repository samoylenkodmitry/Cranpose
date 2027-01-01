use std::{
    cell::Cell,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use cranpose_core::{Composition, CompositionLocalProvider, MemoryApplier, location_key};
use cranpose_services::{
    Notifier, NotifyRequest, local_notifier, publish_notification_permission,
    rememberNotificationsAllowed,
};

use crate::composition_support::serial;

#[derive(Default)]
struct Permission(AtomicBool);

impl Notifier for Permission {
    fn request_permission(&self) {
        panic!("reading permission must never prompt")
    }
    fn allowed(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
    fn notify(&self, _: NotifyRequest) {}
    fn cancel(&self, _: &str) {}
}

#[test]
fn notification_permission_follows_system_answers_in_the_same_composition() {
    let _guard = serial();
    let permission = Arc::new(Permission::default());
    let host = Arc::clone(&permission);
    let mut composition = Composition::new(MemoryApplier::new());
    let seen = Rc::new(Cell::new(None));
    let sink = Rc::clone(&seen);
    composition
        .render(location_key(file!(), line!(), column!()), move || {
            CompositionLocalProvider(
                [local_notifier().provides(Arc::<Permission>::clone(&host))],
                || {
                    sink.set(Some(rememberNotificationsAllowed()));
                },
            );
        })
        .expect("permission reader");
    let runtime = composition.runtime_handle();
    runtime.drain_ui();
    let allowed = seen.get().expect("the state in the composition");
    assert!(!allowed.get_non_reactive());
    for answer in [true, false] {
        permission.0.store(answer, Ordering::Relaxed);
        publish_notification_permission();
        runtime.drain_ui();
        assert_eq!(allowed.get_non_reactive(), answer);
    }
}
