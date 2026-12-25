use std::{
    fs::{self, File},
    io::{ErrorKind, Write},
    path::PathBuf,
    sync::OnceLock,
};

use super::{BlobStore, BlobStoreError, validate_segment};
use crate::host::application_directories;

/// Crash-safe file-backed [`BlobStore`] using temporary file writes and atomic
/// renames inside each namespace directory.
pub struct FileBlobStore {
    explicit_root: Option<PathBuf>,
    resolved_root: OnceLock<PathBuf>,
}

impl Default for FileBlobStore {
    fn default() -> Self {
        Self::new()
    }
}

impl FileBlobStore {
    /// Lazily stores blobs under `blobs/` inside the application's data
    /// directory.
    pub fn new() -> Self {
        Self {
            explicit_root: None,
            resolved_root: OnceLock::new(),
        }
    }

    /// Stores blobs under `root`.
    pub fn at_dir(root: impl Into<PathBuf>) -> Self {
        Self {
            explicit_root: Some(root.into()),
            resolved_root: OnceLock::new(),
        }
    }

    fn root(&self) -> Result<&PathBuf, BlobStoreError> {
        if let Some(root) = self.resolved_root.get() {
            return Ok(root);
        }
        let root = match &self.explicit_root {
            Some(path) => path.clone(),
            None => application_directories()
                .map_err(|_| BlobStoreError::Unavailable)?
                .data
                .join("blobs"),
        };
        let _ = self.resolved_root.set(root);
        self.resolved_root.get().ok_or(BlobStoreError::Unavailable)
    }

    fn namespace_dir(&self, namespace: &str) -> Result<PathBuf, BlobStoreError> {
        validate_segment(namespace)?;
        Ok(self.root()?.join(namespace))
    }

    fn blob_path(&self, namespace: &str, key: &str) -> Result<PathBuf, BlobStoreError> {
        validate_segment(key)?;
        Ok(self.namespace_dir(namespace)?.join(key))
    }
}

impl BlobStore for FileBlobStore {
    fn read(&self, namespace: &str, key: &str) -> Result<Option<Vec<u8>>, BlobStoreError> {
        let path = self.blob_path(namespace, key)?;
        match fs::read(path) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(err) if err.kind() == ErrorKind::NotFound => Ok(None),
            Err(err) => Err(io_error(err)),
        }
    }

    fn write(&self, namespace: &str, key: &str, data: &[u8]) -> Result<(), BlobStoreError> {
        let dir = self.namespace_dir(namespace)?;
        validate_segment(key)?;
        fs::create_dir_all(&dir).map_err(io_error)?;
        let mut temp = tempfile::NamedTempFile::new_in(&dir).map_err(io_error)?;
        temp.write_all(data).map_err(io_error)?;
        temp.as_file().sync_all().map_err(io_error)?;
        temp.persist(dir.join(key))
            .map_err(|err| io_error(err.error))?;
        #[cfg(unix)]
        File::open(&dir)
            .and_then(|directory| directory.sync_all())
            .map_err(io_error)?;
        Ok(())
    }

    fn remove(&self, namespace: &str, key: &str) -> Result<(), BlobStoreError> {
        let path = self.blob_path(namespace, key)?;
        match fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == ErrorKind::NotFound => Ok(()),
            Err(err) => Err(io_error(err)),
        }
    }

    fn list_keys(&self, namespace: &str) -> Result<Vec<String>, BlobStoreError> {
        let dir = self.namespace_dir(namespace)?;
        let entries = match fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(err) if err.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
            Err(err) => return Err(io_error(err)),
        };
        let mut keys = Vec::new();
        for entry in entries {
            let entry = entry.map_err(io_error)?;
            if !entry.file_type().map_err(io_error)?.is_file() {
                continue;
            }
            if let Some(name) = entry.file_name().to_str()
                && validate_segment(name).is_ok()
            {
                keys.push(name.to_owned());
            }
        }
        keys.sort();
        Ok(keys)
    }
}

fn io_error(err: std::io::Error) -> BlobStoreError {
    BlobStoreError::Io(err.to_string())
}
