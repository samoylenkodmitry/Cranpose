// The folder of the pipeline cache files, which several processes of one app
// share.

use std::{
    fs::{File, TryLockError},
    path::Path,
    time::SystemTime,
};

// Another process of the app writes the files of the folder.
pub(crate) struct FolderBusy;

// Keeps other processes from the cache files of a folder until it drops.
pub(crate) struct FolderLock {
    _folder: Option<File>,
}

impl FolderLock {
    // Never waits: the system may have frozen a process that holds the lock.
    // Where a folder takes no lock, as on Windows, the files are written
    // without one.
    pub(crate) fn try_acquire(folder: &Path) -> Result<Self, FolderBusy> {
        let folder = std::fs::create_dir_all(folder)
            .and_then(|()| File::open(folder))
            .ok();
        match folder.as_ref().map(File::try_lock) {
            Some(Err(TryLockError::WouldBlock)) => Err(FolderBusy),
            _ => Ok(Self { _folder: folder }),
        }
    }
}

// The state in which this process read or left a file. Another state means
// that somebody wrote the file since.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct FileStamp {
    modified: SystemTime,
    len: u64,
}

impl FileStamp {
    pub(crate) fn of(path: &Path) -> Option<Self> {
        let metadata = std::fs::metadata(path).ok()?;
        Some(Self {
            modified: metadata.modified().ok()?,
            len: metadata.len(),
        })
    }
}
