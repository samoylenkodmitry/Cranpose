//! Cryptographically secure random bytes across platforms.
//!
//! Applications call [`fill_random`] instead of accessing OS randomness APIs
//! directly. The operating system answers by default, and in a page with the
//! `web-services` feature the browser does. Any other host installs an
//! implementation through [`set_platform_entropy`].

use std::sync::Arc;

use crate::registry::ServiceRegistry;

/// Errors returned when random bytes cannot be produced.
#[derive(thiserror::Error, Debug, Clone, PartialEq, Eq)]
pub enum EntropyError {
    /// No secure entropy source is available or the source failed.
    #[error("secure entropy unavailable: {0}")]
    Unavailable(String),
}

/// Platform provider of cryptographically secure random bytes.
pub trait EntropyProvider: Send + Sync {
    /// Fills `out` with cryptographically secure random bytes.
    fn fill_bytes(&self, out: &mut [u8]) -> Result<(), EntropyError>;
}

/// Shared handle to an [`EntropyProvider`].
pub type EntropyProviderRef = Arc<dyn EntropyProvider>;

static PLATFORM_ENTROPY: ServiceRegistry<dyn EntropyProvider> = ServiceRegistry::new();

/// Installs the platform entropy provider, replacing any previous one.
pub fn set_platform_entropy(provider: EntropyProviderRef) {
    PLATFORM_ENTROPY.set(provider);
}

/// Removes any installed platform entropy provider (tests and teardown).
pub fn clear_platform_entropy() {
    PLATFORM_ENTROPY.clear();
}

/// Fills `out` with cryptographically secure random bytes from the active
/// platform provider or the target's default entropy source.
pub fn fill_random(out: &mut [u8]) -> Result<(), EntropyError> {
    if let Some(provider) = PLATFORM_ENTROPY.get() {
        return provider.fill_bytes(out);
    }
    default_fill_random(out)
}

#[cfg(any(
    not(all(target_arch = "wasm32", target_os = "unknown")),
    feature = "web-services"
))]
fn default_fill_random(out: &mut [u8]) -> Result<(), EntropyError> {
    getrandom::fill(out).map_err(|err| EntropyError::Unavailable(err.to_string()))
}

#[cfg(all(
    target_arch = "wasm32",
    target_os = "unknown",
    not(feature = "web-services")
))]
fn default_fill_random(_out: &mut [u8]) -> Result<(), EntropyError> {
    Err(EntropyError::Unavailable(
        "no entropy provider is installed in this page".to_owned(),
    ))
}
