use std::{
    fs,
    io::{ErrorKind, Write},
    path::PathBuf,
    sync::OnceLock,
};

use tempfile::NamedTempFile;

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
        Ok(self.resolved_root.get_or_init(|| root))
    }

    fn namespace_dir(&self, namespace: &str) -> Result<PathBuf, BlobStoreError> {
        validate_segment(namespace)?;
        Ok(self.root()?.join(namespace))
    }

    fn blob_path(&self, namespace: &str, key: &str) -> Result<PathBuf, BlobStoreError> {
        validate_segment(key)?;
        Ok(self.namespace_dir(namespace)?.join(key))
    }

    // The folder of the namespace, and a file in it that holds `data` and takes
    // the name of the blob with a rename.
    fn temp_blob(
        &self,
        namespace: &str,
        key: &str,
        data: &[u8],
    ) -> Result<(PathBuf, NamedTempFile), BlobStoreError> {
        let dir = self.namespace_dir(namespace)?;
        validate_segment(key)?;
        fs::create_dir_all(&dir)?;
        let mut temp = NamedTempFile::new_in(&dir)?;
        temp.write_all(data)?;
        Ok((dir, temp))
    }
}

impl BlobStore for FileBlobStore {
    fn read(&self, namespace: &str, key: &str) -> Result<Option<Vec<u8>>, BlobStoreError> {
        let path = self.blob_path(namespace, key)?;
        match fs::read(path) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(err) if err.kind() == ErrorKind::NotFound => Ok(None),
            Err(err) => Err(err.into()),
        }
    }

    fn stored_bytes(&self, namespace: &str, key: &str) -> Result<Option<u64>, BlobStoreError> {
        let path = self.blob_path(namespace, key)?;
        // Match list_keys, which includes only regular files.
        match fs::symlink_metadata(path) {
            Ok(data) => Ok(data.is_file().then_some(data.len())),
            Err(err) if err.kind() == ErrorKind::NotFound => Ok(None),
            Err(err) => Err(err.into()),
        }
    }

    fn write(&self, namespace: &str, key: &str, data: &[u8]) -> Result<(), BlobStoreError> {
        let (dir, temp) = self.temp_blob(namespace, key, data)?;
        temp.as_file().sync_all()?;
        temp.persist(dir.join(key)).map_err(|err| err.error)?;
        #[cfg(unix)]
        fs::File::open(&dir)?.sync_all()?;
        Ok(())
    }

    fn write_cached(&self, namespace: &str, key: &str, data: &[u8]) -> Result<(), BlobStoreError> {
        let (dir, temp) = self.temp_blob(namespace, key, data)?;
        temp.persist(dir.join(key)).map_err(|err| err.error)?;
        Ok(())
    }

    fn remove(&self, namespace: &str, key: &str) -> Result<(), BlobStoreError> {
        let path = self.blob_path(namespace, key)?;
        match fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == ErrorKind::NotFound => Ok(()),
            Err(err) => Err(err.into()),
        }
    }

    fn list_keys(&self, namespace: &str) -> Result<Vec<String>, BlobStoreError> {
        let dir = self.namespace_dir(namespace)?;
        let entries = match fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(err) if err.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
            Err(err) => return Err(err.into()),
        };
        let mut keys = Vec::new();
        for entry in entries {
            let entry = entry?;
            if !entry.file_type()?.is_file() {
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
