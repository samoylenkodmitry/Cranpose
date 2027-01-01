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
    Notifier, NotifyRequest, clear_platform_notifier, default_notifier, local_notifier,
    publish_notification_permission, rememberNotificationsAllowed, set_platform_notifier,
};

use crate::composition_support::serial;

#[derive(Default)]
struct Permission {
    granted: AtomicBool,
    opened: AtomicBool,
}

impl Notifier for Permission {
    fn request_permission(&self) {
        panic!("reading permission must never prompt")
    }
    fn supports_settings(&self) -> bool {
        true
    }
    fn open_settings(&self) -> bool {
        self.opened.store(true, Ordering::Relaxed);
        true
    }
    fn allowed(&self) -> bool {
        self.granted.load(Ordering::Relaxed)
    }
    fn notify(&self, _: NotifyRequest) {}
    fn cancel(&self, _: &str) {}
}

#[test]
fn settings_follow_the_active_host_without_granting_access() {
    let _guard = serial();
    let notifier = default_notifier();
    let permission = Arc::new(Permission::default());
    set_platform_notifier(Arc::<Permission>::clone(&permission));
    assert!(notifier.supports_settings());
    assert!(!permission.opened.load(Ordering::Relaxed));
    assert!(notifier.open_settings());
    assert!(permission.opened.load(Ordering::Relaxed));
    assert!(!notifier.allowed());
    clear_platform_notifier();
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
        permission.granted.store(answer, Ordering::Relaxed);
        publish_notification_permission();
        runtime.drain_ui();
        assert_eq!(allowed.get_non_reactive(), answer);
    }
}
