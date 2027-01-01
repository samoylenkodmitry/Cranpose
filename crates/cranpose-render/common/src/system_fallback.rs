//! Fonts of the system for characters missing from an app's own typefaces.
//!
//! Nothing here runs at startup or for characters that the app's own fonts
//! have. A character that no face has is asked of the system once: Android's
//! font matcher, CoreText on Apple systems and fontconfig on Linux name the
//! fonts that have it, and Windows has a list of its fonts. The first of them
//! that opens and draws the character is installed through
//! [`crate::installed_fonts`]. The web and CranOS have no fonts of their own.

use std::sync::{Mutex, PoisonError};

use cranpose_core::collections::map::HashSet;

use crate::installed_fonts::{install_fallback_face, installed_face_covers};

#[cfg(target_os = "android")]
mod android;
#[cfg(any(target_os = "macos", target_os = "ios", target_os = "watchos"))]
mod apple;
#[cfg(target_os = "linux")]
mod fontconfig;
#[cfg(any(target_os = "android", target_os = "linux", target_os = "windows"))]
mod han_region;
#[cfg(any(target_os = "android", target_os = "windows"))]
mod listed;
#[cfg(any(target_os = "android", target_os = "linux", target_os = "windows"))]
mod numbered_font;
#[cfg(any(target_os = "android", target_os = "linux"))]
mod system_library;

#[cfg(target_os = "android")]
use android::faces_for;
#[cfg(any(target_os = "macos", target_os = "ios", target_os = "watchos"))]
use apple::faces_for;
#[cfg(target_os = "linux")]
use fontconfig::faces_for;
#[cfg(target_os = "windows")]
use listed::faces_for;

#[cfg(not(any(
    target_os = "macos",
    target_os = "ios",
    target_os = "watchos",
    target_os = "android",
    target_os = "linux",
    target_os = "windows"
)))]
fn faces_for(
    _ch: char,
    _language: Option<&str>,
) -> impl Iterator<Item = cranpose_text::Typeface> + use<> {
    std::iter::empty()
}

// The characters that the system was asked about: one that is still missing
// then has no font.
static ASKED: Mutex<Option<HashSet<char>>> = Mutex::new(None);

fn is_first_ask(ch: char) -> bool {
    ASKED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get_or_insert_default()
        .insert(ch)
}

// Installs the font that the system draws `ch` with in text of the language of
// the BCP 47 tag `language`, or in the user's own language. An installed face
// that has `ch` already keeps it.
pub(crate) fn load_system_fallback_for(ch: char, language: Option<&str>) {
    if installed_face_covers(ch) || !is_first_ask(ch) {
        return;
    }
    let face = faces_for(ch, language).find(|face| face.covers(ch) && face.is_drawable());
    if let Some(face) = face {
        install_fallback_face(face);
    }
}
