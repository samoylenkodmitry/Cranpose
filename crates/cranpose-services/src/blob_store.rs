//! Namespaced durable binary blob storage across platforms.
//!
//! Unlike [`mod@crate::preferences`], which targets small string settings, a
//! [`BlobStore`] holds arbitrary binary payloads such as encrypted databases,
//! session keys, or cached media metadata. Keys and namespaces are strictly
//! validated so backends can map them safely onto filesystem paths.

use std::sync::{Arc, OnceLock};

use crate::registry::ServiceRegistry;

#[cfg(all(
    not(target_arch = "wasm32"),
    not(target_os = "hermit"),
    not(target_os = "zkvm")
))]
mod file;

#[cfg(all(
    not(target_arch = "wasm32"),
    not(target_os = "hermit"),
    not(target_os = "zkvm")
))]
pub use file::FileBlobStore;

/// Errors returned by a [`BlobStore`].
#[derive(thiserror::Error, Debug, Clone, PartialEq, Eq)]
pub enum BlobStoreError {
    /// Reading, writing, or enumerating stored blobs failed.
    #[error("blob store I/O failed: {0}")]
    Io(String),
    /// A namespace or key failed validation.
    #[error("invalid blob store segment: {0}")]
    InvalidKey(String),
    /// No durable blob store is available on this platform.
    #[error("blob store is not available on this platform")]
    Unavailable,
}

impl From<std::io::Error> for BlobStoreError {
    fn from(err: std::io::Error) -> Self {
        Self::Io(err.to_string())
    }
}

/// Thread-safe, namespaced binary key/value storage.
pub trait BlobStore: Send + Sync {
    /// Reads the blob at `(namespace, key)`, returning `Ok(None)` if absent.
    fn read(&self, namespace: &str, key: &str) -> Result<Option<Vec<u8>>, BlobStoreError>;

    /// Returns the payload length without reading the blob. A missing key gives
    /// `Ok(None)`. Stores without size metadata return [`BlobStoreError::Unavailable`].
    fn stored_bytes(&self, namespace: &str, key: &str) -> Result<Option<u64>, BlobStoreError> {
        validate_segment(namespace)?;
        validate_segment(key)?;
        Err(BlobStoreError::Unavailable)
    }

    /// Atomically writes `data` under `(namespace, key)`. The blob survives a
    /// power loss once this returns, so a file store waits for the disk.
    fn write(&self, namespace: &str, key: &str, data: &[u8]) -> Result<(), BlobStoreError>;

    /// Atomically writes `data` that the app can fetch again, such as a
    /// downloaded picture. A read finds the whole blob as soon as this returns.
    /// It does not wait for the disk, so a power loss may take the blob.
    fn write_cached(&self, namespace: &str, key: &str, data: &[u8]) -> Result<(), BlobStoreError> {
        self.write(namespace, key, data)
    }

    /// Removes the blob at `(namespace, key)`. Succeeds if already absent.
    fn remove(&self, namespace: &str, key: &str) -> Result<(), BlobStoreError>;

    /// Returns every key currently stored in `namespace`, in sorted order.
    fn list_keys(&self, namespace: &str) -> Result<Vec<String>, BlobStoreError>;

    /// Flushes pending writes to durable storage.
    fn flush(&self) -> Result<(), BlobStoreError> {
        Ok(())
    }
}

/// Shared handle to a [`BlobStore`].
pub type BlobStoreRef = Arc<dyn BlobStore>;

static PLATFORM_BLOB_STORE: ServiceRegistry<dyn BlobStore> = ServiceRegistry::new();

/// Installs the platform blob store, replacing any previous one.
pub fn set_platform_blob_store(store: BlobStoreRef) {
    PLATFORM_BLOB_STORE.set(store);
}

/// Removes any installed platform blob store (tests and teardown).
pub fn clear_platform_blob_store() {
    PLATFORM_BLOB_STORE.clear();
}

/// Returns the active blob store: the installed platform backend, or the
/// default backend for this target.
pub fn blob_store() -> BlobStoreRef {
    if let Some(store) = PLATFORM_BLOB_STORE.get() {
        return store;
    }
    default_blob_store()
}

#[cfg(all(
    not(target_arch = "wasm32"),
    not(target_os = "hermit"),
    not(target_os = "zkvm")
))]
fn default_blob_store() -> BlobStoreRef {
    static DEFAULT: OnceLock<BlobStoreRef> = OnceLock::new();
    Arc::clone(DEFAULT.get_or_init(|| Arc::new(FileBlobStore::new()) as BlobStoreRef))
}

#[cfg(not(all(
    not(target_arch = "wasm32"),
    not(target_os = "hermit"),
    not(target_os = "zkvm")
)))]
fn default_blob_store() -> BlobStoreRef {
    static DEFAULT: OnceLock<BlobStoreRef> = OnceLock::new();
    Arc::clone(DEFAULT.get_or_init(|| Arc::new(UnavailableBlobStore) as BlobStoreRef))
}

#[cfg(not(all(
    not(target_arch = "wasm32"),
    not(target_os = "hermit"),
    not(target_os = "zkvm")
)))]
struct UnavailableBlobStore;

#[cfg(not(all(
    not(target_arch = "wasm32"),
    not(target_os = "hermit"),
    not(target_os = "zkvm")
)))]
impl BlobStore for UnavailableBlobStore {
    fn read(&self, namespace: &str, key: &str) -> Result<Option<Vec<u8>>, BlobStoreError> {
        validate_segment(namespace)?;
        validate_segment(key)?;
        Err(BlobStoreError::Unavailable)
    }

    fn write(&self, namespace: &str, key: &str, _data: &[u8]) -> Result<(), BlobStoreError> {
        validate_segment(namespace)?;
        validate_segment(key)?;
        Err(BlobStoreError::Unavailable)
    }

    fn remove(&self, namespace: &str, key: &str) -> Result<(), BlobStoreError> {
        validate_segment(namespace)?;
        validate_segment(key)?;
        Err(BlobStoreError::Unavailable)
    }

    fn list_keys(&self, namespace: &str) -> Result<Vec<String>, BlobStoreError> {
        validate_segment(namespace)?;
        Err(BlobStoreError::Unavailable)
    }
}

// Validates that `segment` is a safe single ASCII path segment containing only
// alphanumeric characters, `-`, `_`, or `.`, without leading dots or `..`.
pub(crate) fn validate_segment(segment: &str) -> Result<(), BlobStoreError> {
    if segment.is_empty()
        || segment.starts_with('.')
        || segment.contains("..")
        || !segment
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
    {
        return Err(BlobStoreError::InvalidKey(segment.to_owned()));
    }
    Ok(())
}
