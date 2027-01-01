//! A device may rotate or revoke its token before any message arrives.
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};

use cranpose_services::{
    PushPlatform, PushProvider, PushToken, clear_platform_push_provider, observe_push_payloads,
    observe_push_token_changes, publish_push_token_change, push_token, set_platform_push_provider,
};

use crate::composition_support::serial;

#[derive(Default)]
struct Provider(Mutex<Option<PushToken>>);

impl PushProvider for Provider {
    fn current_token(&self) -> Option<PushToken> {
        self.0.lock().expect("device registration").clone()
    }

    fn request_registration(&self) {
        panic!("watching the token should not request permission")
    }

    fn platform(&self) -> PushPlatform {
        PushPlatform::Fcm
    }
}

impl Provider {
    fn replace(&self, value: Option<&str>) {
        *self.0.lock().expect("device registration") = value.map(|token| PushToken {
            platform: self.platform(),
            token: token.to_owned(),
        });
        publish_push_token_change();
    }
}

#[test]
fn rotation_wakes_readers_without_a_message_or_a_replay() {
    let _guard = serial();
    let host = Arc::new(Provider::default());
    host.replace(Some("before-startup"));
    set_platform_push_provider(Arc::<Provider>::clone(&host));
    let messages = Arc::new(AtomicUsize::new(0));
    let received = Arc::clone(&messages);
    let _inbox = observe_push_payloads(move |_| {
        received.fetch_add(1, Ordering::Relaxed);
    });
    let events = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&events);
    let watch = observe_push_token_changes(move || {
        seen.lock()
            .expect("observed registration")
            .push(push_token().map(|item| item.token));
    });
    let initial = push_token().expect("initial registration");
    assert!(!format!("{initial:?}").contains(&initial.token));
    assert_eq!(initial.token, "before-startup");
    host.replace(Some("replacement"));
    host.replace(None);
    let next = Arc::new(Provider::default());
    *next.0.lock().expect("replacement provider") = Some(initial);
    set_platform_push_provider(next);
    clear_platform_push_provider();
    drop(watch);
    publish_push_token_change();
    assert_eq!(
        *events.lock().expect("observed registration"),
        [
            Some("replacement".to_owned()),
            None,
            Some("before-startup".to_owned()),
            None
        ]
    );
    assert_eq!(messages.load(Ordering::Relaxed), 0);
}
