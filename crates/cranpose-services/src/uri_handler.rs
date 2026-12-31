use std::rc::Rc;

use cranpose_core::{CompositionLocal, CompositionLocalProvider, compositionLocalOfWithPolicy};
use cranpose_macros::composable;

/// Reason why [`UriHandler::open_uri`] or [`UriHandler::open_uri_in_browser`] failed.
#[derive(thiserror::Error, Debug)]
pub enum UriHandlerError {
    /// The platform failed to open the URL. The text describes the cause.
    #[error("Failed to open URL: {0}")]
    OpenFailed(String),
    /// There is no browser window object to open the URL in.
    #[error("No window object available")]
    NoWindow,
    /// The browser blocked the new window for the URL.
    #[error("Popup blocked for URL: {0}")]
    PopupBlocked(String),
    /// The URI uses a scheme outside the allowed external set (`http`, `https`, `mailto`) or is
    /// not a valid URI.
    #[error("Unsupported URI scheme: {0}")]
    UnsupportedScheme(String),
    /// The requested external browser identifier is empty, invalid, or not installed.
    #[error("Unknown external browser: {0}")]
    UnknownBrowser(String),
    /// The platform has no way to open external links.
    #[error("Opening external links is not supported on this platform: {0}")]
    UnsupportedPlatform(String),
    /// The operation needs a `cranpose-services` feature that is turned off.
    #[error("{operation} requires cranpose-services feature `{feature}`")]
    UnsupportedFeature {
        /// The operation that the build cannot run.
        operation: &'static str,
        /// Name of the `cranpose-services` feature that the operation needs.
        feature: &'static str,
    },
}

/// An external web browser application discovered on the host platform.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExternalBrowser {
    /// Platform-stable browser identifier passed to [`UriHandler::open_uri_in_browser`]
    /// (for example a macOS bundle identifier, Android package name, Linux `.desktop` ID,
    /// Windows browser key, or iOS browser identifier).
    pub id: String,
    /// Human-readable browser name shown in a link chooser (for example `"Safari"` or `"Firefox"`).
    pub display_name: String,
    /// Whether this browser is the platform's default handler for `https://` links, when known.
    pub is_default: bool,
}

/// Opens a URI, such as a web link, in the application the platform picks for it.
pub trait UriHandler {
    /// Opens `uri` outside the app, for example in the system browser. Returns an error when the
    /// platform cannot open it.
    fn open_uri(&self, uri: &str) -> Result<(), UriHandlerError>;

    /// Lists external web browsers installed on the host platform that can open `http`/`https`
    /// links directly. Returns an empty list when the platform does not support per-link browser
    /// selection.
    fn available_browsers(&self) -> Vec<ExternalBrowser> {
        Vec::new()
    }

    /// Opens an `http://` or `https://` `uri` in the specific external browser identified by
    /// `browser_id` (from [`Self::available_browsers`]).
    fn open_uri_in_browser(&self, uri: &str, browser_id: &str) -> Result<(), UriHandlerError> {
        validate_web_uri(uri)?;
        validate_browser_id(browser_id)?;
        Err(UriHandlerError::UnsupportedPlatform(
            "selecting a specific external browser is not supported on this platform".into(),
        ))
    }
}

/// Shared handle to a [`UriHandler`].
pub type UriHandlerRef = Rc<dyn UriHandler>;

/// Installs a platform URI handler, replacing any previously installed one.
///
/// Registered handlers take precedence over the built-in per-platform opener,
/// so a backend with main-thread UIKit access can open links the app sandbox
/// forbids launching through a subprocess. The iOS backend registers a
/// `UIApplication`-based opener this way (see `cranpose::ios`), because
/// spawning `open`/`xdg-open` is not available inside the iOS sandbox.
pub fn set_platform_uri_handler(handler: UriHandlerRef) {
    crate::thread_state::with(|state| *state.uri_handler.borrow_mut() = Some(handler));
}

/// Removes any registered platform URI handler (tests and teardown).
pub fn clear_platform_uri_handler() {
    crate::thread_state::with(|state| *state.uri_handler.borrow_mut() = None);
}

fn registered_platform_uri_handler() -> Option<UriHandlerRef> {
    crate::thread_state::with(|state| state.uri_handler.borrow().clone())
}

/// Validates that `uri` uses an allowed external scheme (`http`, `https`, or `mailto`) and
/// contains no control characters.
pub fn validate_external_uri(uri: &str) -> Result<(), UriHandlerError> {
    if uri.chars().any(char::is_control) {
        return Err(UriHandlerError::UnsupportedScheme(
            "URI contains control characters".into(),
        ));
    }
    let parsed = url::Url::parse(uri)
        .map_err(|err| UriHandlerError::UnsupportedScheme(format!("{uri} ({err})")))?;
    match parsed.scheme() {
        "http" | "https" if parsed.host().is_some() => Ok(()),
        "mailto" => Ok(()),
        scheme => Err(UriHandlerError::UnsupportedScheme(scheme.to_string())),
    }
}

/// Validates that `uri` uses an allowed web scheme (`http` or `https`), has a host, and contains
/// no control characters.
pub fn validate_web_uri(uri: &str) -> Result<(), UriHandlerError> {
    if uri.chars().any(char::is_control) {
        return Err(UriHandlerError::UnsupportedScheme(
            "URI contains control characters".into(),
        ));
    }
    let parsed = url::Url::parse(uri)
        .map_err(|err| UriHandlerError::UnsupportedScheme(format!("{uri} ({err})")))?;
    match parsed.scheme() {
        "http" | "https" if parsed.host().is_some() => Ok(()),
        scheme => Err(UriHandlerError::UnsupportedScheme(scheme.to_string())),
    }
}

/// Validates that `browser_id` is non-empty and contains no control characters.
pub fn validate_browser_id(browser_id: &str) -> Result<&str, UriHandlerError> {
    let trimmed = browser_id.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
        return Err(UriHandlerError::UnknownBrowser(browser_id.to_owned()));
    }
    Ok(trimmed)
}

/// Opens `uri` using the crate's built-in system default opener, bypassing any registered
/// platform [`UriHandler`]. Platform backends call this to delegate default `open_uri` behavior
/// without recursing.
pub fn open_system_default_uri(uri: &str) -> Result<(), UriHandlerError> {
    validate_external_uri(uri)?;

    #[cfg(all(
        not(target_arch = "wasm32"),
        not(target_os = "android"),
        feature = "uri-native"
    ))]
    {
        open::that(uri).map_err(|err| UriHandlerError::OpenFailed(format!("{err:?}")))?;
        Ok(())
    }

    #[cfg(all(target_arch = "wasm32", feature = "uri-web"))]
    {
        let window = web_sys::window().ok_or(UriHandlerError::NoWindow)?;
        let opened = window
            .open_with_url_and_target(uri, "_blank")
            .map_err(|err| UriHandlerError::OpenFailed(format!("{err:?}")))?;
        if opened.is_none() {
            Err(UriHandlerError::PopupBlocked(uri.to_string()))
        } else {
            Ok(())
        }
    }

    #[cfg(all(target_os = "android", feature = "uri-android"))]
    {
        webbrowser::open(uri).map_err(|err| UriHandlerError::OpenFailed(err.to_string()))?;
        Ok(())
    }

    #[cfg(all(
        not(target_arch = "wasm32"),
        not(target_os = "android"),
        not(feature = "uri-native")
    ))]
    {
        let _ = uri;
        Err(UriHandlerError::UnsupportedFeature {
            operation: "native URI opening",
            feature: "uri-native",
        })
    }

    #[cfg(all(target_arch = "wasm32", not(feature = "uri-web")))]
    {
        let _ = uri;
        Err(UriHandlerError::UnsupportedFeature {
            operation: "web URI opening",
            feature: "uri-web",
        })
    }

    #[cfg(all(target_os = "android", not(feature = "uri-android")))]
    {
        let _ = uri;
        Err(UriHandlerError::UnsupportedFeature {
            operation: "Android URI opening",
            feature: "uri-android",
        })
    }
}

struct PlatformUriHandler;

impl UriHandler for PlatformUriHandler {
    fn open_uri(&self, uri: &str) -> Result<(), UriHandlerError> {
        if let Some(handler) = registered_platform_uri_handler() {
            return handler.open_uri(uri);
        }
        open_system_default_uri(uri)
    }

    fn available_browsers(&self) -> Vec<ExternalBrowser> {
        registered_platform_uri_handler().map_or_else(Vec::new, |h| h.available_browsers())
    }

    fn open_uri_in_browser(&self, uri: &str, browser_id: &str) -> Result<(), UriHandlerError> {
        validate_web_uri(uri)?;
        let id = validate_browser_id(browser_id)?;
        if let Some(handler) = registered_platform_uri_handler() {
            return handler.open_uri_in_browser(uri, id);
        }
        Err(UriHandlerError::UnsupportedPlatform(
            "selecting a specific external browser is not supported on this platform".into(),
        ))
    }
}

/// Lists external web browsers available on the host platform.
pub fn available_external_browsers() -> Vec<ExternalBrowser> {
    default_uri_handler().available_browsers()
}

/// Opens an `http://` or `https://` `uri` in the external browser identified by `browser_id`.
pub fn open_uri_in_browser(uri: &str, browser_id: &str) -> Result<(), UriHandlerError> {
    default_uri_handler().open_uri_in_browser(uri, browser_id)
}

/// Returns the handler that opens a URI through a registered platform handler or else the
/// built-in opener of the current platform.
pub fn default_uri_handler() -> UriHandlerRef {
    Rc::new(PlatformUriHandler)
}

/// The URI handler a composable reads. It is the platform handler unless a composition local
/// provider above it supplies another one.
pub fn local_uri_handler() -> CompositionLocal<UriHandlerRef> {
    crate::composition_locals::cached_local(
        |locals| &locals.uri_handler,
        || compositionLocalOfWithPolicy(default_uri_handler, Rc::ptr_eq),
    )
}

/// Provides the platform URI handler to `content` through [`local_uri_handler`].
#[composable]
pub fn ProvideUriHandler(content: impl FnOnce()) {
    let uri_handler = cranpose_core::remember(default_uri_handler).with(|state| Rc::clone(state));
    let uri_local = local_uri_handler();

    CompositionLocalProvider([uri_local.provides(uri_handler)], move || {
        content();
    });
}

#[cfg(test)]
#[path = "tests/uri_handler_tests.rs"]
mod tests;
