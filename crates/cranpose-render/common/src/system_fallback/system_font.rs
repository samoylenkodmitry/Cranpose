//! A font of the system by its file and its place in it.

use std::{
    path::PathBuf,
    sync::{Mutex, MutexGuard, PoisonError},
};

use cranpose_text::Typeface;

use crate::font_file::font_file;

// Which font of its file a font is: its PostScript name on Apple systems,
// which CoreText gives, and its number elsewhere, 0 in a file with one font.
#[cfg(any(target_os = "macos", target_os = "ios", target_os = "watchos"))]
pub(super) type Place = String;
#[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "watchos")))]
pub(super) type Place = u32;

#[derive(Clone, PartialEq, Eq)]
pub(super) struct SystemFont {
    pub(super) path: PathBuf,
    pub(super) place: Place,
}

struct Opened {
    font: SystemFont,
    // `None` for a font that the text engine cannot draw with.
    face: Option<Typeface>,
}

// The fonts opened so far. A system names the same font for many characters,
// also one that lacks them or that the text engine cannot read.
static OPENED: Mutex<Vec<Opened>> = Mutex::new(Vec::new());

fn opened() -> MutexGuard<'static, Vec<Opened>> {
    OPENED.lock().unwrap_or_else(PoisonError::into_inner)
}

impl SystemFont {
    // `None` for a file that is missing or that holds no such font, and for a
    // font whose glyphs the text engine does not read.
    pub(super) fn face(&self) -> Option<Typeface> {
        if let Some(known) = opened().iter().find(|known| known.font == *self) {
            return known.face.clone();
        }
        let face = self.open().filter(Typeface::is_drawable);
        opened().push(Opened {
            font: self.clone(),
            face: face.clone(),
        });
        face
    }

    #[cfg(any(target_os = "macos", target_os = "ios", target_os = "watchos"))]
    fn open(&self) -> Option<Typeface> {
        Typeface::from_collection_by_name(font_file(&self.path).ok()?, &self.place).ok()
    }

    #[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "watchos")))]
    fn open(&self) -> Option<Typeface> {
        Typeface::from_collection(font_file(&self.path).ok()?, self.place).ok()
    }
}
