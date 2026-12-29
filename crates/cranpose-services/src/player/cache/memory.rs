//! Media files in memory, for a page that has no disk.

use std::{collections::BTreeMap, io, sync::Arc};

use parking_lot::Mutex;

use super::{
    MediaCacheError,
    parts::{PartGrid, PartSet},
};
use crate::media::MediaItem;

pub(super) struct Store;

pub(super) struct StoredEntry {
    bytes: Option<Arc<[u8]>>,
    pub(super) byte_len: u64,
    pub(super) last_access: u64,
    pub(super) whole: bool,
}

// The parts of one item. They live as long as somebody reads the item.
pub(in crate::player) struct PartFile {
    grid: PartGrid,
    parts: Mutex<BTreeMap<u64, Arc<[u8]>>>,
}

impl Store {
    pub(super) fn entry(&self, _key: &str, access: u64) -> StoredEntry {
        StoredEntry {
            bytes: None,
            byte_len: 0,
            last_access: access,
            whole: false,
        }
    }

    pub(super) fn write_whole(
        &self,
        _key: &str,
        bytes: &[u8],
        access: u64,
    ) -> Result<StoredEntry, MediaCacheError> {
        Ok(StoredEntry {
            bytes: Some(Arc::from(bytes)),
            byte_len: bytes.len() as u64,
            last_access: access,
            whole: true,
        })
    }

    pub(super) fn part_file(&self, _key: &str, grid: PartGrid) -> (PartFile, PartSet) {
        let file = PartFile {
            grid,
            parts: Mutex::default(),
        };
        (file, PartSet::empty(grid))
    }
}

impl StoredEntry {
    pub(super) fn remove(&self) {}

    pub(super) fn resolve(&self, original: &MediaItem) -> MediaItem {
        let mut resolved = original.clone();
        if let Some(bytes) = &self.bytes {
            resolved.bytes = Some(Arc::clone(bytes));
            resolved.source = None;
        }
        resolved
    }
}

impl PartFile {
    pub(in crate::player) fn read(&self, offset: u64, out: &mut [u8]) -> io::Result<()> {
        let part = self.grid.part_at(offset);
        let within = usize::try_from(offset - self.grid.start(part)).map_err(io::Error::other)?;
        let parts = self.parts.lock();
        let bytes = parts
            .get(&part)
            .and_then(|bytes| bytes.get(within..within + out.len()))
            .ok_or(io::ErrorKind::UnexpectedEof)?;
        out.copy_from_slice(bytes);
        Ok(())
    }

    pub(in crate::player) fn write(&self, part: u64, bytes: &[u8]) -> io::Result<()> {
        self.parts.lock().insert(part, Arc::from(bytes));
        Ok(())
    }

    pub(in crate::player) fn finish(&self) {}

    pub(in crate::player) fn discard(&self) {
        self.close();
    }

    pub(in crate::player) fn close(&self) {
        self.parts.lock().clear();
    }

    pub(in crate::player) fn touch(&self) {}
}
