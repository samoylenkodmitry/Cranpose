//! Android's font matcher, which names the font that the system draws a
//! character with. Android has it since 10, and older ones keep to the names
//! of their font files.
#![expect(unsafe_code, reason = "the font matcher is a C library")]

use std::{
    ffi::{CStr, CString, OsStr, c_char, c_void},
    os::unix::ffi::OsStrExt,
    path::PathBuf,
    sync::OnceLock,
};

use cranpose_text::Typeface;

use super::{listed, numbered_font::NumberedFont, system_library::SystemLibrary};

type MatcherPointer = *mut c_void;
type FontPointer = *mut c_void;

// The functions of `android/font_matcher.h` and `android/font.h` that name a
// font.
struct FontMatcher {
    create: unsafe extern "C" fn() -> MatcherPointer,
    destroy: unsafe extern "C" fn(MatcherPointer),
    set_locales: unsafe extern "C" fn(MatcherPointer, *const c_char),
    pick: unsafe extern "C" fn(
        MatcherPointer,
        *const c_char,
        *const u16,
        u32,
        *mut u32,
    ) -> FontPointer,
    close: unsafe extern "C" fn(FontPointer),
    path: unsafe extern "C" fn(FontPointer) -> *const c_char,
    index: unsafe extern "C" fn(FontPointer) -> usize,
}

fn font_matcher() -> Option<&'static FontMatcher> {
    static FOUND: OnceLock<Option<FontMatcher>> = OnceLock::new();
    FOUND.get_or_init(resolve).as_ref()
}

fn resolve() -> Option<FontMatcher> {
    let library = SystemLibrary::open(c"libandroid.so")?;
    // SAFETY: each field has the signature that the headers give its function.
    unsafe {
        Some(FontMatcher {
            create: library.function(c"AFontMatcher_create")?,
            destroy: library.function(c"AFontMatcher_destroy")?,
            set_locales: library.function(c"AFontMatcher_setLocales")?,
            pick: library.function(c"AFontMatcher_match")?,
            close: library.function(c"AFont_close")?,
            path: library.function(c"AFont_getFontFilePath")?,
            index: library.function(c"AFont_getCollectionIndex")?,
        })
    }
}

impl FontMatcher {
    // The font of `ch` in text of `languages`, a list of BCP 47 tags. For a
    // character that no font has it is the system's own.
    fn font_for(&self, ch: char, languages: &CStr) -> NumberedFont {
        let mut units = [0; 2];
        let units = ch.encode_utf16(&mut units);
        let length = if units.len() == 2 { 2 } else { 1 };
        // SAFETY: the matcher lives until `destroy`, and the font with its
        // path until `close`. The matcher reads `length` units of text, and
        // takes null in place of the length of the run. None of the
        // functions returns null.
        unsafe {
            let matcher = (self.create)();
            (self.set_locales)(matcher, languages.as_ptr());
            let font = (self.pick)(
                matcher,
                c"sans-serif".as_ptr(),
                units.as_ptr(),
                length,
                std::ptr::null_mut(),
            );
            let path = CStr::from_ptr((self.path)(font));
            let found = NumberedFont {
                path: PathBuf::from(OsStr::from_bytes(path.to_bytes())),
                index: u32::try_from((self.index)(font)).unwrap_or(0),
            };
            (self.close)(font);
            (self.destroy)(matcher);
            found
        }
    }
}

pub(super) fn faces_for(
    ch: char,
    language: Option<&str>,
) -> impl Iterator<Item = Typeface> + use<> {
    let matcher = font_matcher();
    let named = matcher.and_then(|matcher| {
        let language = language.map(str::to_owned).or_else(sys_locale::get_locale);
        let languages = CString::new(language.unwrap_or_default()).unwrap_or_default();
        matcher.font_for(ch, &languages).open()
    });
    let listed = matcher
        .is_none()
        .then(|| listed::faces_for(ch, language));
    named.into_iter().chain(listed.into_iter().flatten())
}
