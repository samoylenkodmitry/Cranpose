//! Pinning launcher or home-screen shortcuts across platforms (Android
//! `ShortcutManager.requestPinShortcut`, macOS `.webloc`, Linux XDG
//! `.desktop`, Windows `.url`).
//!
//! Applications check [`home_shortcut_supported`] before surfacing a pin action
//! (platforms without a programmatic shortcut API such as iOS and web browsers
//! return `false`, allowing apps to offer native share / browser instructions).
//! Calling [`pin_home_shortcut`] validates the request and reports whether the
//! shortcut was written immediately ([`HomeShortcutOutcome::Pinned`]) or handed
//! off to an OS confirmation prompt ([`HomeShortcutOutcome::PendingConfirmation`]).

use std::sync::Arc;

use thiserror::Error;

use crate::registry::ServiceRegistry;

/// Shortcut description passed to [`pin_home_shortcut`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HomeShortcutRequest {
    /// Stable application-scoped identifier used to deduplicate or update the shortcut.
    pub id: String,
    /// Human-readable title displayed under the shortcut icon.
    pub label: String,
    /// Deep link or `https://` / `http://` URI launched when the shortcut is opened.
    pub uri: String,
    /// Optional PNG-encoded icon image bytes.
    pub icon_png: Option<Vec<u8>>,
}

impl HomeShortcutRequest {
    /// Creates a shortcut request without an explicit icon image.
    #[must_use]
    pub fn new(id: impl Into<String>, label: impl Into<String>, uri: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            uri: uri.into(),
            icon_png: None,
        }
    }

    /// Attaches PNG icon bytes to the shortcut request.
    #[must_use]
    pub fn with_icon_png(mut self, icon_png: Vec<u8>) -> Self {
        self.icon_png = Some(icon_png);
        self
    }
}

/// How the operating system handled a [`pin_home_shortcut`] request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HomeShortcutOutcome {
    /// The shortcut file or launcher entry was created immediately.
    Pinned,
    /// The operating system accepted the request and is presenting a
    /// confirmation prompt to the user.
    PendingConfirmation,
}

/// Failure modes returned by [`pin_home_shortcut`].
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum HomeShortcutError {
    /// The active platform or launcher does not support pinning shortcuts.
    #[error("pinning home-screen shortcuts is not supported on this platform")]
    Unsupported,
    /// The request failed validation (empty field, control character, or disallowed scheme).
    #[error("invalid home-screen shortcut request: {0}")]
    InvalidRequest(String),
    /// The operating system failed to create or submit the shortcut.
    #[error("failed to pin home-screen shortcut: {0}")]
    Failed(String),
}

/// Platform backend implementing home-screen / launcher shortcut creation.
pub trait HomeShortcutBackend: Send + Sync {
    /// Whether the active platform and launcher support pinning shortcuts.
    fn supports_home_shortcut(&self) -> bool {
        true
    }

    /// Pins `request` on the user's home screen or desktop launcher.
    fn pin_shortcut(
        &self,
        request: &HomeShortcutRequest,
    ) -> Result<HomeShortcutOutcome, HomeShortcutError>;
}

/// Shared handle to a [`HomeShortcutBackend`].
pub type HomeShortcutBackendRef = Arc<dyn HomeShortcutBackend>;

static BACKEND: ServiceRegistry<dyn HomeShortcutBackend> = ServiceRegistry::new();

/// Installs the platform home-shortcut backend, replacing any previous one.
pub fn set_platform_home_shortcut(backend: HomeShortcutBackendRef) {
    BACKEND.set(backend);
}

/// Removes any registered home-shortcut backend (tests and teardown).
pub fn clear_platform_home_shortcut() {
    BACKEND.clear();
}

/// Whether the active platform supports pinning shortcuts programmatically.
#[must_use]
pub fn home_shortcut_supported() -> bool {
    BACKEND
        .get()
        .is_some_and(|backend| backend.supports_home_shortcut())
}

/// Validates and pins `request` through the installed platform backend.
pub fn pin_home_shortcut(
    request: HomeShortcutRequest,
) -> Result<HomeShortcutOutcome, HomeShortcutError> {
    let normalized = validate_request(request)?;
    let Some(backend) = BACKEND.get() else {
        return Err(HomeShortcutError::Unsupported);
    };
    if !backend.supports_home_shortcut() {
        return Err(HomeShortcutError::Unsupported);
    }
    backend.pin_shortcut(&normalized)
}

fn has_control_chars(text: &str) -> bool {
    text.chars().any(char::is_control)
}

fn validate_uri(uri: &str) -> Result<(), HomeShortcutError> {
    if uri.is_empty() {
        return Err(HomeShortcutError::InvalidRequest("uri is empty".into()));
    }
    if has_control_chars(uri) {
        return Err(HomeShortcutError::InvalidRequest(
            "uri contains control characters".into(),
        ));
    }
    let Some((scheme, rest)) = uri.split_once(':') else {
        return Err(HomeShortcutError::InvalidRequest(
            "uri must include a scheme".into(),
        ));
    };
    if rest.is_empty() {
        return Err(HomeShortcutError::InvalidRequest(
            "uri body after scheme is empty".into(),
        ));
    }
    let mut chars = scheme.chars();
    let valid_scheme = chars
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic())
        && chars.all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '+' | '-' | '.'));
    if !valid_scheme {
        return Err(HomeShortcutError::InvalidRequest(format!(
            "invalid uri scheme '{scheme}'"
        )));
    }
    let lower = scheme.to_ascii_lowercase();
    if matches!(lower.as_str(), "javascript" | "data" | "vbscript" | "file") {
        return Err(HomeShortcutError::InvalidRequest(format!(
            "disallowed uri scheme '{lower}'"
        )));
    }
    Ok(())
}

fn validate_request(
    request: HomeShortcutRequest,
) -> Result<HomeShortcutRequest, HomeShortcutError> {
    let id = request.id.trim().to_owned();
    if id.is_empty() || has_control_chars(&id) {
        return Err(HomeShortcutError::InvalidRequest(
            "id must be non-empty without control characters".into(),
        ));
    }
    let label = request.label.trim().to_owned();
    if label.is_empty() || has_control_chars(&label) {
        return Err(HomeShortcutError::InvalidRequest(
            "label must be non-empty without control characters".into(),
        ));
    }
    let uri = request.uri.trim().to_owned();
    validate_uri(&uri)?;
    let icon_png = request.icon_png.filter(|bytes| !bytes.is_empty());
    Ok(HomeShortcutRequest {
        id,
        label,
        uri,
        icon_png,
    })
}

#[cfg(test)]
#[path = "tests/home_shortcut_tests.rs"]
mod tests;
