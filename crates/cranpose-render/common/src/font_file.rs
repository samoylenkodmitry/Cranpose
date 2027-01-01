//! Font files, each held once for the life of the process.

use std::{
    fs::File,
    io,
    ops::RangeInclusive,
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard, PoisonError},
    thread,
    time::SystemTime,
};

use cranpose_text::FontBytes;

use crate::{font_source::FontLoadError, mapped_file::map_for_good};

// The sizes of the mapped files that a worker reads through. A smaller one
// comes in with the first letters, as the system reads what lies around each
// of them too. Text needs little of a larger one, such as the 191 MB of emoji
// on macOS.
const READ_AHEAD: RangeInclusive<usize> = 1 << 20..=32 << 20;

struct FontFile {
    path: PathBuf,
    state: Option<FileState>,
    contents: FontContents,
}

// What tells a file that changed since it was read, without reading it.
#[derive(Clone, Copy, PartialEq)]
struct FileState {
    len: u64,
    modified: SystemTime,
}

impl FileState {
    // `None` where the file system does not say when the file changed.
    fn of(path: &Path) -> Option<Self> {
        let metadata = std::fs::metadata(path).ok()?;
        Some(Self {
            len: metadata.len(),
            modified: metadata.modified().ok()?,
        })
    }
}

// A font's bytes, which live as long as the process.
#[derive(Clone, Copy)]
pub(crate) enum FontContents {
    // Memory of the process: a font embedded in the app, or a copy of a file
    // that the process may write, since that would change the file's contents.
    InMemory(&'static [u8]),
    // The file itself: the system reads the parts that text needs and shares
    // them with every process that maps the file.
    Mapped(&'static [u8]),
}

impl FontContents {
    fn is_copy_of(&self, read: &[u8]) -> bool {
        matches!(self, Self::InMemory(bytes) if *bytes == read)
    }
}

impl From<FontContents> for FontBytes {
    fn from(contents: FontContents) -> Self {
        match contents {
            FontContents::InMemory(bytes) => Self::Static(bytes),
            FontContents::Mapped(bytes) => Self::Mapped(bytes),
        }
    }
}

static FONT_FILES: Mutex<Vec<FontFile>> = Mutex::new(Vec::new());

fn font_files() -> MutexGuard<'static, Vec<FontFile>> {
    FONT_FILES.lock().unwrap_or_else(PoisonError::into_inner)
}

// The contents of the font file at `path`, the same bytes as before while the
// file is unchanged.
pub(crate) fn font_file(path: &Path) -> Result<FontContents, FontLoadError> {
    let state = FileState::of(path);
    let unchanged = |file: &&FontFile| state.is_some() && file.state == state && file.path == path;
    if let Some(file) = font_files().iter().find(unchanged) {
        return Ok(file.contents);
    }
    let contents = if let Some(mapped) = map_system_file(path) {
        FontContents::Mapped(mapped)
    } else {
        let read = std::fs::read(path).map_err(|source| FontLoadError::Read {
            path: path.to_path_buf(),
            source,
        })?;
        if let Some(file) = font_files()
            .iter_mut()
            .find(|file| file.path == path && file.contents.is_copy_of(&read))
        {
            file.state = state;
            return Ok(file.contents);
        }
        FontContents::InMemory(Box::leak(read.into_boxed_slice()))
    };
    font_files().push(FontFile {
        path: path.to_path_buf(),
        state,
        contents,
    });
    Ok(contents)
}

// The file at `path` mapped into memory, `None` for one that the process may
// write: an app that writes its own font file again would change the letters
// on the screen or cut the mapping short. The system's fonts are never such.
fn map_system_file(path: &Path) -> Option<&'static [u8]> {
    if File::options().write(true).open(path).is_ok() {
        return None;
    }
    let file = File::open(path).ok()?;
    let mapped = map_for_good(&file).ok()?;
    if READ_AHEAD.contains(&mapped.len()) {
        read_ahead(file);
    }
    Some(mapped)
}

// Lets a worker read `file` through once and drop what it reads: the system
// keeps the pages, so the letters of a later frame need not wait for the disk.
// The letters of one page of Chinese lie all over a font of 20 MB.
fn read_ahead(mut file: File) {
    let reader = thread::Builder::new().name("cranpose-font-read".into());
    drop(reader.spawn(move || io::copy(&mut file, &mut io::sink())));
}
