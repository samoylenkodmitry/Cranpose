//! Media files on the disk.
//!
//! The bytes of an item stand in `<key>.cache` at the offsets of the item itself. While parts are
//! missing, `<key>.index` names the ones that are here. The index comes to the disk before the
//! first byte and goes away after the last one, so a `.cache` file without an index is whole.

use std::{
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use parking_lot::Mutex;

use super::{
    MediaCacheError,
    parts::{PartGrid, PartSet},
};
use crate::media::{MediaItem, uri_for_path};

const DATA: &str = "cache";
const INDEX: &str = "index";
const HEADER_BYTES: usize = 16;
// A damaged header must not ask for a set of any size.
const MOST_PARTS: u64 = 1 << 24;

pub(super) struct Store {
    dir: PathBuf,
}

pub(super) struct StoredEntry {
    path: PathBuf,
    pub(super) byte_len: u64,
    pub(super) last_access: u64,
    pub(super) whole: bool,
}

// The file of one item, which can have gaps.
pub(in crate::player) struct PartFile {
    path: PathBuf,
    grid: PartGrid,
    open: Mutex<Option<OpenFile>>,
}

struct OpenFile {
    data: File,
    // A whole file has no index.
    index: Option<File>,
}

impl Store {
    pub(super) fn open(
        dir: PathBuf,
    ) -> Result<(Self, Vec<(String, StoredEntry)>), MediaCacheError> {
        fs::create_dir_all(&dir)?;
        let mut entries = Vec::new();
        for entry in fs::read_dir(&dir)?.flatten() {
            let path = entry.path();
            let (Some(key), Some(extension)) = (
                path.file_stem().and_then(|name| name.to_str()),
                path.extension().and_then(|name| name.to_str()),
            ) else {
                continue;
            };
            match extension {
                DATA => {
                    if let Some(found) = stored_entry(&path) {
                        entries.push((key.to_owned(), found));
                    }
                }
                INDEX if !path.with_extension(DATA).exists() => remove_file(&path),
                _ => {}
            }
        }
        Ok((Self { dir }, entries))
    }

    pub(super) fn entry(&self, key: &str, access: u64) -> StoredEntry {
        StoredEntry {
            path: self.path(key),
            byte_len: 0,
            last_access: access,
            whole: false,
        }
    }

    pub(super) fn write_whole(
        &self,
        key: &str,
        bytes: &[u8],
        access: u64,
    ) -> Result<StoredEntry, MediaCacheError> {
        let path = self.path(key);
        let temporary = self.dir.join(format!("{key}.{access}.tmp"));
        fs::write(&temporary, bytes)?;
        if let Err(error) = fs::rename(&temporary, &path) {
            remove_file(&temporary);
            return Err(error.into());
        }
        remove_file(&path.with_extension(INDEX));
        Ok(StoredEntry {
            path,
            byte_len: bytes.len() as u64,
            last_access: access,
            whole: true,
        })
    }

    // The file under `key` with the parts that an earlier run left there. A file of another size
    // or with other parts goes away first.
    pub(super) fn part_file(&self, key: &str, grid: PartGrid) -> (PartFile, PartSet) {
        let path = self.path(key);
        let found = stored_parts(&path, grid).unwrap_or_else(|| {
            remove_both(&path);
            PartSet::empty(grid)
        });
        let file = PartFile {
            path,
            grid,
            open: Mutex::new(None),
        };
        (file, found)
    }

    pub(super) fn directory(&self) -> &Path {
        &self.dir
    }

    fn path(&self, key: &str) -> PathBuf {
        self.dir.join(format!("{key}.{DATA}"))
    }
}

impl StoredEntry {
    pub(super) fn path(&self) -> &Path {
        &self.path
    }

    pub(super) fn remove(&self) {
        remove_both(&self.path);
    }

    pub(super) fn resolve(&self, original: &MediaItem) -> MediaItem {
        let mut resolved = original.clone();
        resolved.uri = uri_for_path(&self.path);
        resolved.bytes = None;
        resolved.source = None;
        resolved
    }
}

impl PartFile {
    pub(in crate::player) fn path(&self) -> &Path {
        &self.path
    }

    pub(in crate::player) fn read(&self, offset: u64, out: &mut [u8]) -> io::Result<()> {
        self.with_open(|file| {
            file.data.seek(SeekFrom::Start(offset))?;
            file.data.read_exact(out)
        })
    }

    pub(in crate::player) fn write(&self, part: u64, bytes: &[u8]) -> io::Result<()> {
        let start = self.grid.start(part);
        self.with_open(|file| {
            file.data.seek(SeekFrom::Start(start))?;
            file.data.write_all(bytes)?;
            // The index names a part only after its bytes.
            match &mut file.index {
                Some(index) => {
                    index.write_all(&u32::try_from(part).map_err(io::Error::other)?.to_le_bytes())
                }
                None => Ok(()),
            }
        })
    }

    // Marks the file as whole.
    pub(in crate::player) fn finish(&self) {
        if let Some(file) = &mut *self.open.lock() {
            file.index = None;
        }
        remove_file(&self.path.with_extension(INDEX));
    }

    // Removes what the disk has. The next write begins a new file.
    pub(in crate::player) fn discard(&self) {
        self.locked(|open| {
            *open = None;
            remove_both(&self.path);
        });
    }

    // Lets go of the files, which somebody removed.
    pub(in crate::player) fn close(&self) {
        *self.open.lock() = None;
    }

    // Tells the next run that this item was in use now.
    pub(in crate::player) fn touch(&self) {
        let touched = File::options()
            .write(true)
            .open(&self.path)
            .and_then(|file| file.set_modified(SystemTime::now()));
        if let Err(error) = touched
            && error.kind() != io::ErrorKind::NotFound
        {
            log::debug!("media cache: touch {} failed: {error}", self.path.display());
        }
    }

    fn with_open<T>(&self, work: impl FnOnce(&mut OpenFile) -> io::Result<T>) -> io::Result<T> {
        self.locked(|open| {
            let file = match open {
                Some(file) => file,
                None => open.insert(OpenFile::at(&self.path, self.grid)?),
            };
            work(file)
        })
    }

    // Nobody opens or removes the files during `work`.
    fn locked<T>(&self, work: impl FnOnce(&mut Option<OpenFile>) -> T) -> T {
        work(&mut self.open.lock())
    }
}

impl OpenFile {
    fn at(path: &Path, grid: PartGrid) -> io::Result<Self> {
        let mut options = File::options();
        options.read(true).write(true).create(true).truncate(false);
        let index_path = path.with_extension(INDEX);
        if path.exists() && !index_path.exists() {
            let data = File::open(path)?;
            return Ok(Self { data, index: None });
        }
        let mut index = options.open(index_path)?;
        if index.metadata()?.len() < HEADER_BYTES as u64 {
            index.set_len(0)?;
            index.write_all(&header(grid))?;
        }
        index.seek(SeekFrom::End(0))?;
        Ok(Self {
            data: options.open(path)?,
            index: Some(index),
        })
    }
}

impl From<io::Error> for MediaCacheError {
    fn from(error: io::Error) -> Self {
        Self::Io(error.to_string())
    }
}

fn header(grid: PartGrid) -> [u8; HEADER_BYTES] {
    let mut header = [0; HEADER_BYTES];
    header[..8].copy_from_slice(&grid.size.to_le_bytes());
    header[8..].copy_from_slice(&grid.part_bytes.to_le_bytes());
    header
}

fn stored_entry(path: &Path) -> Option<StoredEntry> {
    let data = fs::metadata(path).ok().filter(fs::Metadata::is_file)?;
    let index = read_index(path);
    Some(StoredEntry {
        path: path.to_path_buf(),
        whole: index.is_none(),
        byte_len: index.map_or(data.len(), |parts| parts.bytes()),
        last_access: data
            .modified()
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |since| since.as_secs()),
    })
}

// `None` means that the file is not there or belongs to another division.
fn stored_parts(path: &Path, grid: PartGrid) -> Option<PartSet> {
    let len = fs::metadata(path).ok()?.len();
    match read_index(path) {
        Some(parts) => (parts.grid() == grid).then_some(parts),
        None if len == grid.size => {
            let mut parts = PartSet::empty(grid);
            (0..grid.parts()).for_each(|part| parts.insert(part));
            Some(parts)
        }
        None => None,
    }
}

// A part that does not lie within the file is not here: the run before ended in the middle.
fn read_index(path: &Path) -> Option<PartSet> {
    let index = fs::read(path.with_extension(INDEX)).ok()?;
    let len = fs::metadata(path).map_or(0, |data| data.len());
    let number = |at: usize| {
        let bytes = index.get(at..at + 8)?;
        Some(u64::from_le_bytes(bytes.try_into().ok()?))
    };
    let grid = PartGrid::new(number(0).unwrap_or(0), number(8).unwrap_or(0));
    if grid.parts() > MOST_PARTS {
        return None;
    }
    let mut parts = PartSet::empty(grid);
    let (named, _) = index
        .get(HEADER_BYTES..)
        .unwrap_or_default()
        .as_chunks::<4>();
    for part in named {
        let part = u64::from(u32::from_le_bytes(*part));
        if grid.start(part) + grid.len_of(part) <= len {
            parts.insert(part);
        }
    }
    Some(parts)
}

fn remove_both(path: &Path) {
    remove_file(path);
    remove_file(&path.with_extension(INDEX));
}

fn remove_file(path: &Path) {
    if let Err(error) = fs::remove_file(path)
        && error.kind() != io::ErrorKind::NotFound
    {
        log::debug!("media cache: remove {} failed: {error}", path.display());
    }
}
