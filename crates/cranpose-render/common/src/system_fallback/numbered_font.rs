//! A font by its file and its number in it.

use std::path::PathBuf;

use cranpose_text::Typeface;

use crate::font_file::font_file;

#[derive(Clone, Debug)]
pub(super) struct NumberedFont {
    pub(super) path: PathBuf,
    // Which font of its file it is: 0 in a file with one.
    pub(super) index: u32,
}

impl NumberedFont {
    // `None` for a file that is missing or that holds no such font.
    pub(super) fn open(self) -> Option<Typeface> {
        Typeface::from_collection(font_file(&self.path).ok()?, self.index).ok()
    }
}
