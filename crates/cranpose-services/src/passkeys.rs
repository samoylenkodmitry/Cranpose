//! Creating and signing in with platform passkeys (WebAuthn / FIDO2), such as
//! iCloud Keychain on Apple devices, Credential Manager on Android 14+, and
//! `navigator.credentials` on the web.
//!
//! An application receives WebAuthn `PublicKeyCredentialCreationOptions` or
//! `PublicKeyCredentialRequestOptions` JSON from its server and passes it to
//! [`register_passkey`] or [`authenticate_passkey`]. The platform shows its own
//! biometric / system sheet and returns the resulting WebAuthn credential
//! material without exposing private keys to the application.
//!
//! On Android the backend is included only when the application's build script
//! declares `cranpose_capabilities::Use::passkeys()`. On iOS and macOS the
//! `cranpose` feature `passkeys` links AuthenticationServices. On the web the
//! browser's WebAuthn API is wired automatically when available. Elsewhere
//! (Linux, Windows, watchOS, CranOS, or a build without the service),
//! [`passkey_availability`] returns [`PasskeyAvailability::Unsupported`] and
//! requests resolve immediately with [`PasskeyError::Unsupported`].

use std::{
    fmt,
    future::Future,
    pin::Pin,
    sync::{Arc, OnceLock},
    task::{Context, Poll, Waker},
};

use cranpose_core::ProcessIds;
use parking_lot::Mutex;

pub use crate::passkeys_wire::{
    ParsedAssertionOptions, ParsedRegistrationOptions, base64url_decode, base64url_encode,
    parse_assertion_options, parse_assertion_response_json, parse_registration_options,
    parse_registration_response_json,
};
use crate::{
    LifecycleObserver, LifecycleState, current_lifecycle_state, observe_lifecycle,
    passkeys_wire::validate_options_json, registry::ServiceRegistry,
};

/// Whether the current platform and build can display a passkey sheet.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum PasskeyAvailability {
    /// This platform or build has no passkey provider.
    #[default]
    Unsupported,
    /// The platform can present native WebAuthn passkey prompts.
    Available,
}

impl PasskeyAvailability {
    /// Whether [`register_passkey`] and [`authenticate_passkey`] can open a
    /// platform passkey prompt.
    pub const fn is_available(self) -> bool {
        matches!(self, Self::Available)
    }
}

/// Why a passkey registration or sign-in prompt did not produce a credential.
#[derive(thiserror::Error, Clone, Debug, PartialEq, Eq)]
pub enum PasskeyError {
    /// This platform or build has no passkey provider.
    #[error("passkeys are not supported on this platform or build")]
    Unsupported,
    /// The WebAuthn options JSON was empty or malformed.
    #[error("invalid WebAuthn options: {0}")]
    InvalidOptions(String),
    /// The person dismissed the system passkey sheet or the OS cancelled it.
    #[error("passkey prompt was cancelled")]
    Cancelled,
    /// No matching passkey was found on the device.
    #[error("no matching passkey found on this device")]
    NoCredentials,
    /// Another passkey prompt is already active.
    #[error("another passkey prompt is already active")]
    Busy,
    /// The platform authenticator reported an error.
    #[error("passkey authentication failed: {0}")]
    Failed(String),
}

/// Identifier correlating one passkey prompt with its completion callback.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PasskeyRequest(u64);

impl PasskeyRequest {
    /// The numeric identifier carried through platform callbacks.
    pub const fn id(self) -> u64 {
        self.0
    }

    /// Reconstructs a request handle from the numeric identifier returned by a
    /// platform callback.
    pub const fn from_id(id: u64) -> Self {
        Self(id)
    }
}

/// WebAuthn attestation payload produced by [`register_passkey`].
#[derive(Clone, PartialEq, Eq)]
pub struct PasskeyRegistrationResponse {
    /// Base64url-encoded credential identifier.
    pub id: String,
    /// Raw credential identifier bytes.
    pub raw_id: Vec<u8>,
    /// UTF-8 serialized WebAuthn `clientDataJSON`.
    pub client_data_json: String,
    /// Raw CBOR WebAuthn attestation object bytes.
    pub attestation_object: Vec<u8>,
}

impl fmt::Debug for PasskeyRegistrationResponse {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PasskeyRegistrationResponse")
            .field("id", &self.id)
            .field("raw_id_len", &self.raw_id.len())
            .field("client_data_len", &self.client_data_json.len())
            .field("attestation_len", &self.attestation_object.len())
            .finish()
    }
}

/// WebAuthn assertion payload produced by [`authenticate_passkey`].
#[derive(Clone, PartialEq, Eq)]
pub struct PasskeyAssertionResponse {
    /// Base64url-encoded credential identifier.
    pub id: String,
    /// Raw credential identifier bytes.
    pub raw_id: Vec<u8>,
    /// UTF-8 serialized WebAuthn `clientDataJSON`.
    pub client_data_json: String,
    /// Raw WebAuthn authenticator data bytes.
    pub authenticator_data: Vec<u8>,
    /// Raw WebAuthn assertion signature bytes.
    pub signature: Vec<u8>,
    /// Raw WebAuthn `userHandle` bytes returned by the authenticator.
    pub user_handle: Vec<u8>,
}

impl fmt::Debug for PasskeyAssertionResponse {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PasskeyAssertionResponse")
            .field("id", &self.id)
            .field("raw_id_len", &self.raw_id.len())
            .field("client_data_len", &self.client_data_json.len())
            .field("authenticator_data_len", &self.authenticator_data.len())
            .field("signature_len", &self.signature.len())
            .field("user_handle_len", &self.user_handle.len())
            .finish()
    }
}

/// Platform implementation of WebAuthn passkey ceremonies, installed by the
/// platform backend.
pub trait PasskeyProvider: Send + Sync {
    /// Reports whether the platform can show passkey prompts without showing UI.
    fn availability(&self) -> PasskeyAvailability;

    /// Presents the platform passkey creation sheet for `options_json`. The
    /// backend must call [`finish_passkey_registration`] once with `request`.
    fn register(&self, request: PasskeyRequest, options_json: &str);

    /// Presents the platform passkey sign-in sheet for `options_json`. The
    /// backend must call [`finish_passkey_assertion`] once with `request`.
    fn authenticate(&self, request: PasskeyRequest, options_json: &str);
}

static PLATFORM: ServiceRegistry<dyn PasskeyProvider> =
    ServiceRegistry::declared("Use::passkeys()");

static NEXT_REQUEST: ProcessIds = ProcessIds::starting_at(1);

enum PendingKind {
    Registration(Arc<Mutex<Slot<PasskeyRegistrationResponse>>>),
    Assertion(Arc<Mutex<Slot<PasskeyAssertionResponse>>>),
}

struct Slot<T> {
    result: Option<Result<T, PasskeyError>>,
    wakers: Vec<Waker>,
}

impl<T> Default for Slot<T> {
    fn default() -> Self {
        Self {
            result: None,
            wakers: Vec::new(),
        }
    }
}

impl<T> Slot<T> {
    fn ready(result: Result<T, PasskeyError>) -> Arc<Mutex<Self>> {
        Arc::new(Mutex::new(Self {
            result: Some(result),
            wakers: Vec::new(),
        }))
    }

    fn complete(&mut self, result: Result<T, PasskeyError>) -> Vec<Waker> {
        self.result = Some(result);
        std::mem::take(&mut self.wakers)
    }
}

struct OpenPrompt {
    request: PasskeyRequest,
    kind: PendingKind,
    waiting_options: Option<String>,
}

static OPEN: Mutex<Option<OpenPrompt>> = Mutex::new(None);
static FOREGROUND: OnceLock<LifecycleObserver> = OnceLock::new();

/// Installs the platform passkey provider, or removes it with `None`. Removing
/// the provider completes any active prompt with [`PasskeyError::Unsupported`].
pub fn set_platform_passkey_provider(provider: Option<Arc<dyn PasskeyProvider>>) {
    match provider {
        Some(provider) => PLATFORM.set(provider),
        None => {
            PLATFORM.clear();
            let open = OPEN.lock().take();
            if let Some(prompt) = open {
                complete_prompt_error(prompt.kind, PasskeyError::Unsupported);
            }
        }
    }
}

fn complete_prompt_error(kind: PendingKind, error: PasskeyError) {
    let wakers = match kind {
        PendingKind::Registration(slot) => slot.lock().complete(Err(error)),
        PendingKind::Assertion(slot) => slot.lock().complete(Err(error)),
    };
    for waker in wakers {
        waker.wake();
    }
}

fn provider() -> Option<Arc<dyn PasskeyProvider>> {
    #[cfg(all(target_arch = "wasm32", feature = "web-services"))]
    PLATFORM.adopt(crate::web::passkeys::provider);
    PLATFORM.get()
}

/// Reports whether the device and build can present passkey sheets. Never
/// prompts.
pub fn passkey_availability() -> PasskeyAvailability {
    provider().map_or(PasskeyAvailability::Unsupported, |provider| {
        provider.availability()
    })
}

/// Starts a WebAuthn passkey registration prompt using standard
/// `PublicKeyCredentialCreationOptions` JSON.
///
/// Only one passkey prompt can be active at a time; concurrent calls resolve
/// immediately with [`PasskeyError::Busy`]. If the application is not currently
/// in [`LifecycleState::Resumed`], the prompt waits until foreground return.
pub fn register_passkey(options_json: &str) -> PasskeyRegistrationFuture {
    if provider().is_none() {
        return PasskeyRegistrationFuture::ready(Err(PasskeyError::Unsupported));
    }
    if let Err(err) = validate_options_json(options_json) {
        return PasskeyRegistrationFuture::ready(Err(err));
    }
    let mut open = OPEN.lock();
    if open.is_some() {
        return PasskeyRegistrationFuture::ready(Err(PasskeyError::Busy));
    }
    let slot = Arc::new(Mutex::new(Slot::default()));
    *open = Some(OpenPrompt {
        request: PasskeyRequest(NEXT_REQUEST.next()),
        kind: PendingKind::Registration(Arc::clone(&slot)),
        waiting_options: Some(options_json.to_owned()),
    });
    drop(open);
    ensure_foreground_dispatch();
    PasskeyRegistrationFuture { slot }
}

/// Starts a WebAuthn passkey sign-in prompt using standard
/// `PublicKeyCredentialRequestOptions` JSON.
///
/// Only one passkey prompt can be active at a time; concurrent calls resolve
/// immediately with [`PasskeyError::Busy`]. If the application is not currently
/// in [`LifecycleState::Resumed`], the prompt waits until foreground return.
pub fn authenticate_passkey(options_json: &str) -> PasskeyAssertionFuture {
    if provider().is_none() {
        return PasskeyAssertionFuture::ready(Err(PasskeyError::Unsupported));
    }
    if let Err(err) = validate_options_json(options_json) {
        return PasskeyAssertionFuture::ready(Err(err));
    }
    let mut open = OPEN.lock();
    if open.is_some() {
        return PasskeyAssertionFuture::ready(Err(PasskeyError::Busy));
    }
    let slot = Arc::new(Mutex::new(Slot::default()));
    *open = Some(OpenPrompt {
        request: PasskeyRequest(NEXT_REQUEST.next()),
        kind: PendingKind::Assertion(Arc::clone(&slot)),
        waiting_options: Some(options_json.to_owned()),
    });
    drop(open);
    ensure_foreground_dispatch();
    PasskeyAssertionFuture { slot }
}

fn ensure_foreground_dispatch() {
    FOREGROUND.get_or_init(|| {
        observe_lifecycle(|event| {
            if event.to == LifecycleState::Resumed {
                show_waiting();
            }
        })
    });
    if current_lifecycle_state() == LifecycleState::Resumed {
        show_waiting();
    }
}

#[derive(Clone, Copy)]
enum Ceremony {
    Registration,
    Assertion,
}

fn show_waiting() {
    let waiting = {
        let mut open = OPEN.lock();
        let taken = match open.as_mut() {
            Some(prompt) if prompt.waiting_options.is_some() && prompt_future_dropped(prompt) => {
                *open = None;
                None
            }
            Some(prompt) => {
                let ceremony = match prompt.kind {
                    PendingKind::Registration(_) => Ceremony::Registration,
                    PendingKind::Assertion(_) => Ceremony::Assertion,
                };
                let request = prompt.request;
                let options = prompt.waiting_options.take();
                Some((request, ceremony, options))
            }
            None => None,
        };
        drop(open);
        taken.and_then(|(request, ceremony, options)| {
            options.map(|options| (request, ceremony, options))
        })
    };
    let Some((request, ceremony, options)) = waiting else {
        return;
    };
    match (provider(), ceremony) {
        (Some(provider), Ceremony::Registration) => provider.register(request, &options),
        (Some(provider), Ceremony::Assertion) => provider.authenticate(request, &options),
        (None, Ceremony::Registration) => {
            finish_passkey_registration(request, Err(PasskeyError::Unsupported));
        }
        (None, Ceremony::Assertion) => {
            finish_passkey_assertion(request, Err(PasskeyError::Unsupported));
        }
    }
}

fn prompt_future_dropped(prompt: &OpenPrompt) -> bool {
    match &prompt.kind {
        PendingKind::Registration(slot) => Arc::strong_count(slot) == 1,
        PendingKind::Assertion(slot) => Arc::strong_count(slot) == 1,
    }
}

/// Completes the active registration prompt matching `request`. Backends call
/// this once from any thread; mismatched or stale request IDs are ignored.
pub fn finish_passkey_registration(
    request: PasskeyRequest,
    result: Result<PasskeyRegistrationResponse, PasskeyError>,
) {
    let slot = {
        let mut open = OPEN.lock();
        match open.as_ref() {
            Some(prompt)
                if prompt.request == request
                    && matches!(prompt.kind, PendingKind::Registration(_)) =>
            {
                match open.take().map(|p| p.kind) {
                    Some(PendingKind::Registration(slot)) => Some(slot),
                    _ => None,
                }
            }
            _ => None,
        }
    };
    let Some(slot) = slot else {
        log::debug!("cranpose: passkey registration answer arrived for a closed prompt");
        return;
    };
    let wakers = slot.lock().complete(result);
    for waker in wakers {
        waker.wake();
    }
}

/// Completes the active sign-in assertion prompt matching `request`. Backends
/// call this once from any thread; mismatched or stale request IDs are ignored.
pub fn finish_passkey_assertion(
    request: PasskeyRequest,
    result: Result<PasskeyAssertionResponse, PasskeyError>,
) {
    let slot = {
        let mut open = OPEN.lock();
        match open.as_ref() {
            Some(prompt)
                if prompt.request == request
                    && matches!(prompt.kind, PendingKind::Assertion(_)) =>
            {
                match open.take().map(|p| p.kind) {
                    Some(PendingKind::Assertion(slot)) => Some(slot),
                    _ => None,
                }
            }
            _ => None,
        }
    };
    let Some(slot) = slot else {
        log::debug!("cranpose: passkey assertion answer arrived for a closed prompt");
        return;
    };
    let wakers = slot.lock().complete(result);
    for waker in wakers {
        waker.wake();
    }
}

/// Future resolved when a passkey registration sheet finishes.
#[must_use = "awaiting this future delivers the registered passkey credential"]
pub struct PasskeyRegistrationFuture {
    slot: Arc<Mutex<Slot<PasskeyRegistrationResponse>>>,
}

impl PasskeyRegistrationFuture {
    fn ready(result: Result<PasskeyRegistrationResponse, PasskeyError>) -> Self {
        Self {
            slot: Slot::ready(result),
        }
    }
}

impl fmt::Debug for PasskeyRegistrationFuture {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PasskeyRegistrationFuture")
            .field("ready", &self.slot.lock().result.is_some())
            .finish()
    }
}

fn poll_slot<T>(slot: &Mutex<Slot<T>>, context: &mut Context<'_>) -> Poll<Result<T, PasskeyError>> {
    let mut guard = slot.lock();
    if let Some(result) = guard.result.take() {
        return Poll::Ready(result);
    }
    let waker = context.waker();
    if !guard.wakers.iter().any(|known| known.will_wake(waker)) {
        guard.wakers.push(waker.clone());
    }
    Poll::Pending
}

impl Future for PasskeyRegistrationFuture {
    type Output = Result<PasskeyRegistrationResponse, PasskeyError>;

    fn poll(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Self::Output> {
        poll_slot(&self.slot, context)
    }
}

/// Future resolved when a passkey sign-in sheet finishes.
#[must_use = "awaiting this future delivers the signed passkey assertion"]
pub struct PasskeyAssertionFuture {
    slot: Arc<Mutex<Slot<PasskeyAssertionResponse>>>,
}

impl PasskeyAssertionFuture {
    fn ready(result: Result<PasskeyAssertionResponse, PasskeyError>) -> Self {
        Self {
            slot: Slot::ready(result),
        }
    }
}

impl fmt::Debug for PasskeyAssertionFuture {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PasskeyAssertionFuture")
            .field("ready", &self.slot.lock().result.is_some())
            .finish()
    }
}

impl Future for PasskeyAssertionFuture {
    type Output = Result<PasskeyAssertionResponse, PasskeyError>;

    fn poll(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Self::Output> {
        poll_slot(&self.slot, context)
    }
}

/// Observes passkey availability across lifecycle changes without prompting.
#[expect(non_snake_case, reason = "names follow Compose's casing")]
#[track_caller]
pub fn rememberPasskeyAvailability() -> PasskeyAvailability {
    let lifecycle = crate::rememberLifecycleState().get();
    cranpose_core::rememberKeyed(lifecycle, |_| passkey_availability())
}

#[cfg(test)]
#[path = "tests/passkeys_tests.rs"]
mod tests;
