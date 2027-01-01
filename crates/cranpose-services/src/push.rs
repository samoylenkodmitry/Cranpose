//! Remote push notification registration, device tokens, and incoming payloads.
//!
//! Platform hosts install a [`PushProvider`] with [`set_platform_push_provider`]
//! and forward received push messages through [`publish_push_payload`]. Payloads
//! delivered before any observer attaches wait in an inbox and replay to the
//! first subscriber. Hosts call [`publish_push_token_change`] when registration
//! completes or the system replaces or revokes a token.

use std::sync::Arc;

use crate::{
    inbox::{Inbox, InboxObserver},
    registry::ServiceRegistry,
};

/// Remote push transport used by a platform provider.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PushPlatform {
    /// Apple Push Notification service for standard notifications.
    Apns,
    /// Apple PushKit VoIP push notifications.
    ApnsVoip,
    /// Firebase Cloud Messaging on Android.
    Fcm,
    /// Browser Web Push API.
    WebPush,
    /// Local-only notification delivery without a remote push token.
    LocalOnly,
}

/// Device registration token issued by a remote push transport.
#[derive(Clone, PartialEq, Eq)]
pub struct PushToken {
    /// Transport that issued this token.
    pub platform: PushPlatform,
    /// Opaque device token string for sending to an application backend.
    pub token: String,
}

impl std::fmt::Debug for PushToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PushToken")
            .field("platform", &self.platform)
            .finish_non_exhaustive()
    }
}

/// Incoming remote push notification payload delivered by the platform host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PushPayload {
    /// Raw JSON body delivered by the push service.
    pub raw_json: String,
    /// Notification title extracted by the platform, if present.
    pub title: Option<String>,
    /// Notification body text extracted by the platform, if present.
    pub body: Option<String>,
}

/// Platform integration for remote push registration and token lookup.
pub trait PushProvider: Send + Sync {
    /// Returns the currently registered push token, if available.
    fn current_token(&self) -> Option<PushToken>;

    /// Requests asynchronous push registration from the platform service.
    fn request_registration(&self);

    /// Reports the push transport handled by this provider.
    fn platform(&self) -> PushPlatform;
}

/// Shared handle to a [`PushProvider`].
pub type PushProviderRef = Arc<dyn PushProvider>;

static PLATFORM_PUSH: ServiceRegistry<dyn PushProvider> = ServiceRegistry::new();
static PUSH_PAYLOADS: Inbox<PushPayload> = Inbox::new("push payload");
static TOKEN_CHANGES: Inbox<()> = Inbox::new("push registration change");

/// Installs the platform push provider, replacing any previous one.
pub fn set_platform_push_provider(provider: PushProviderRef) {
    PLATFORM_PUSH.set(provider);
    publish_push_token_change();
}

/// Removes any installed platform push provider (tests and teardown).
pub fn clear_platform_push_provider() {
    PLATFORM_PUSH.clear();
    publish_push_token_change();
}

/// Returns the installed platform push provider, if any.
pub fn push_provider() -> Option<PushProviderRef> {
    PLATFORM_PUSH.get()
}

/// Returns the current device push token from the installed provider, if any.
pub fn push_token() -> Option<PushToken> {
    push_provider().and_then(|provider| provider.current_token())
}

/// Tells live subscribers to read [`push_token`] again. A host calls this after
/// updating [`PushProvider::current_token`] and releasing any provider lock.
/// Installing or removing a provider sends this signal automatically.
pub fn publish_push_token_change() {
    TOKEN_CHANGES.notify_observers(());
}

/// Watches for registration changes independently of message delivery.
/// Subscribe before the initial read of [`push_token`] to cover a change
/// during startup. No token or old event is queued for a future subscriber.
/// Drop the returned handle to stop observing.
pub fn observe_push_token_changes(observer: impl Fn() + Send + Sync + 'static) -> InboxObserver {
    TOKEN_CHANGES.observe(move |()| observer())
}

/// Asks the installed platform push provider to register for push delivery.
pub fn request_push_registration() {
    if let Some(provider) = push_provider() {
        provider.request_registration();
    }
}

/// Publishes a received push payload to all observers, buffering it if none
/// are currently attached.
pub fn publish_push_payload(payload: PushPayload) {
    PUSH_PAYLOADS.publish(payload);
}

/// Registers `observer` for incoming push payloads, replaying any buffered
/// payloads that arrived before subscription.
pub fn observe_push_payloads(
    observer: impl Fn(PushPayload) + Send + Sync + 'static,
) -> InboxObserver {
    PUSH_PAYLOADS.observe(observer)
}

/// Discards buffered push payloads awaiting an observer.
pub fn clear_push_payloads() {
    PUSH_PAYLOADS.clear();
}
