//! Font files an app installs while it runs, such as a font pack it
//! downloaded after launch.
//!
//! Fonts made before an install keep laying out with their own faces. Their
//! holder asks [`TextFonts::with_installed_faces`] once a frame and, after an
//! install, gets the fonts with the installed faces after their own.
//!
//! [`TextFonts::with_installed_faces`]: crate::text_fonts::TextFonts::with_installed_faces

use std::{
    path::Path,
    sync::{
        Mutex, PoisonError,
        atomic::{AtomicUsize, Ordering},
    },
};

use cranpose_text::{Typeface, TypefaceError};
use cranpose_ui::text::{FontFamily, FontStyle, FontWeight};

use crate::{
    font_file::{FontContents, font_file},
    font_source::FontLoadError,
};

static INSTALLED: Mutex<Vec<Typeface>> = Mutex::new(Vec::new());
/// How many faces `INSTALLED` holds, read without its lock every frame.
static INSTALLED_COUNT: AtomicUsize = AtomicUsize::new(0);

/// Installs the font file at `path` as `family`, with one face at each of
/// `weights`; a variable font is instanced at each weight.
///
/// Text laid out from the next frame on uses the faces for the characters the
/// app's own fonts lack, and a style naming `family` selects them; text that
/// names no family keeps the app's own faces, also for the letters the
/// installed font has too. The file is opened once and kept for the life of
/// the process; installing it again adds nothing.
pub fn install_font_file(
    family: &FontFamily,
    path: &Path,
    weights: &[FontWeight],
) -> Result<(), FontLoadError> {
    install(family, font_file(path)?, weights).map_err(|source| FontLoadError::Parse {
        path: path.to_path_buf(),
        source,
    })
}

/// Installs a font the app holds for the life of the process, such as one
/// embedded in it, as [`install_font_file`] installs a file.
pub fn install_font_bytes(
    family: &FontFamily,
    bytes: &'static [u8],
    weights: &[FontWeight],
) -> Result<(), FontLoadError> {
    install(family, FontContents::InMemory(bytes), weights)
        .map_err(|source| FontLoadError::ParseBytes { source })
}

fn install(
    family: &FontFamily,
    font: FontContents,
    weights: &[FontWeight],
) -> Result<(), TypefaceError> {
    let faces = weights
        .iter()
        .map(|&weight| Typeface::from_registered(family, weight, FontStyle::Normal, font, &[]))
        .collect::<Result<Vec<_>, _>>()?;
    let mut installed = INSTALLED.lock().unwrap_or_else(PoisonError::into_inner);
    for face in faces {
        let known = installed.iter().any(|known| {
            known.content_hash() == face.content_hash()
                && known.weight() == face.weight()
                && known.registered_family() == face.registered_family()
        });
        if !known {
            installed.push(face);
        }
    }
    INSTALLED_COUNT.store(installed.len(), Ordering::Release);
    Ok(())
}

/// Installs the font file at `path` as an unregistered fallback typeface.
///
/// Unlike [`install_font_file`], the face does not claim a named family; it
/// only supplies glyphs missing from the app's own typefaces.
pub fn install_fallback_file(path: &Path) -> Result<(), FontLoadError> {
    let face = Typeface::from_bytes(font_file(path)?).map_err(|source| FontLoadError::Parse {
        path: path.to_path_buf(),
        source,
    })?;
    install_fallback_face(face);
    Ok(())
}

pub(crate) fn installed_face_covers(ch: char) -> bool {
    let installed = INSTALLED.lock().unwrap_or_else(PoisonError::into_inner);
    installed.iter().any(|face| face.covers(ch))
}

pub(crate) fn install_fallback_face(face: Typeface) {
    let mut installed = INSTALLED.lock().unwrap_or_else(PoisonError::into_inner);
    let known = installed.iter().any(|known| {
        known.content_hash() == face.content_hash() && known.registered_family().is_none()
    });
    if !known {
        installed.push(face);
        INSTALLED_COUNT.store(installed.len(), Ordering::Release);
    }
}

/// How many faces were installed: it grows with every install, so a holder
/// that saw the same number has every installed face.
pub fn installed_font_generation() -> usize {
    INSTALLED_COUNT.load(Ordering::Acquire)
}

pub(crate) fn installed_faces() -> Vec<Typeface> {
    INSTALLED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}
