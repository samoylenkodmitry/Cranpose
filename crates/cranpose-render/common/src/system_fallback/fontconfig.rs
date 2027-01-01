//! fontconfig, which orders the fonts of a Linux system for a language. Each
//! desktop has its library. A system without it offers no fonts.
#![expect(unsafe_code, reason = "fontconfig is a C library")]

use std::{
    ffi::{CStr, CString, OsStr, c_char, c_int, c_void},
    os::unix::ffi::OsStrExt,
    path::PathBuf,
    ptr::{NonNull, null, null_mut},
    sync::{Mutex, MutexGuard, PoisonError},
};

use cranpose_text::{HanRegion, Typeface};

use super::{numbered_font::NumberedFont, system_library::SystemLibrary};

type Config = *mut c_void;
type Pattern = *mut c_void;
type Charset = *mut c_void;

#[repr(C)]
struct FontSet {
    len: c_int,
    _room: c_int,
    // `None` in a set without fonts.
    fonts: Option<NonNull<Pattern>>,
}

const MATCH: c_int = 0;
const TRIMMED: c_int = 1;

// The functions of `fontconfig.h` that order fonts.
struct Library {
    create_pattern: unsafe extern "C" fn() -> Pattern,
    destroy_pattern: unsafe extern "C" fn(Pattern),
    add_string: unsafe extern "C" fn(Pattern, *const c_char, *const c_char) -> c_int,
    substitute_configured: unsafe extern "C" fn(Config, Pattern, c_int) -> c_int,
    substitute_default: unsafe extern "C" fn(Pattern),
    sort: unsafe extern "C" fn(Config, Pattern, c_int, *mut Charset, *mut c_int) -> *mut FontSet,
    string: unsafe extern "C" fn(Pattern, *const c_char, c_int, *mut *const c_char) -> c_int,
    integer: unsafe extern "C" fn(Pattern, *const c_char, c_int, *mut c_int) -> c_int,
    charset: unsafe extern "C" fn(Pattern, *const c_char, c_int, *mut Charset) -> c_int,
    has_char: unsafe extern "C" fn(Charset, u32) -> c_int,
}

// The system's fonts in the order of preference for one language, without
// those that add no character to the ones before them.
struct Order {
    language: Option<CString>,
    fonts: NonNull<FontSet>,
}

// SAFETY: fontconfig never frees or changes the set, and nothing else has a
// pointer to it.
unsafe impl Send for Order {}

struct Fontconfig {
    // `None` on a system without the library.
    library: Option<Library>,
    orders: Vec<Order>,
}

// The library and the orders made so far; `None` before the first character
// that the app's fonts lack.
static FONTCONFIG: Mutex<Option<Fontconfig>> = Mutex::new(None);

fn fontconfig() -> MutexGuard<'static, Option<Fontconfig>> {
    FONTCONFIG.lock().unwrap_or_else(PoisonError::into_inner)
}

fn resolve() -> Option<Library> {
    let library = SystemLibrary::open(c"libfontconfig.so.1")?;
    // SAFETY: each field has the signature that fontconfig.h gives its
    // function.
    unsafe {
        Some(Library {
            create_pattern: library.function(c"FcPatternCreate")?,
            destroy_pattern: library.function(c"FcPatternDestroy")?,
            add_string: library.function(c"FcPatternAddString")?,
            substitute_configured: library.function(c"FcConfigSubstitute")?,
            substitute_default: library.function(c"FcDefaultSubstitute")?,
            sort: library.function(c"FcFontSort")?,
            string: library.function(c"FcPatternGetString")?,
            integer: library.function(c"FcPatternGetInteger")?,
            charset: library.function(c"FcPatternGetCharSet")?,
            has_char: library.function(c"FcCharSetHasChar")?,
        })
    }
}

impl Library {
    // The system's fonts for sans-serif text of `language`, or of the user's
    // own language.
    fn order(&self, language: Option<&CStr>) -> Option<NonNull<FontSet>> {
        // SAFETY: the pattern lives until `destroy_pattern`, and fontconfig
        // copies the strings. A null configuration stands for the user's,
        // which the first call reads.
        unsafe {
            let pattern = (self.create_pattern)();
            (self.add_string)(pattern, c"family".as_ptr(), c"sans-serif".as_ptr());
            if let Some(language) = language {
                (self.add_string)(pattern, c"lang".as_ptr(), language.as_ptr());
            }
            (self.substitute_configured)(null_mut(), pattern, MATCH);
            (self.substitute_default)(pattern);
            let mut result = 0;
            let fonts = (self.sort)(null_mut(), pattern, TRIMMED, null_mut(), &mut result);
            (self.destroy_pattern)(pattern);
            NonNull::new(fonts)
        }
    }

    // The file of `font` when the font has `ch`.
    fn file_with(&self, font: Pattern, ch: char) -> Option<NumberedFont> {
        let (mut charset, mut path, mut index) = (null_mut(), null(), 0);
        // SAFETY: the font belongs to a set that lives for ever, and so do its
        // charset and the string of its path. Each call writes its value or
        // says by another result than 0 that the font has none.
        unsafe {
            if (self.charset)(font, c"charset".as_ptr(), 0, &mut charset) != 0
                || (self.has_char)(charset, u32::from(ch)) == 0
                || (self.string)(font, c"file".as_ptr(), 0, &mut path) != 0
            {
                return None;
            }
            (self.integer)(font, c"index".as_ptr(), 0, &mut index);
            // The upper half of the index numbers the instances of a variable
            // font.
            Some(NumberedFont {
                path: PathBuf::from(OsStr::from_bytes(CStr::from_ptr(path).to_bytes())),
                index: u32::try_from(index & 0xFFFF).unwrap_or(0),
            })
        }
    }

    fn files_with(&self, fonts: NonNull<FontSet>, ch: char) -> Vec<NumberedFont> {
        // SAFETY: fontconfig made the set, which lives for ever.
        let set = unsafe { fonts.as_ref() };
        let Some(fonts) = set.fonts else {
            return Vec::new();
        };
        let len = usize::try_from(set.len).unwrap_or(0);
        // SAFETY: the set has `len` fonts, which live as long as it does.
        let fonts = unsafe { std::slice::from_raw_parts(fonts.as_ptr(), len) };
        fonts
            .iter()
            .filter_map(|&font| self.file_with(font, ch))
            .collect()
    }
}

impl Fontconfig {
    fn files_with(&mut self, ch: char, language: Option<CString>) -> Vec<NumberedFont> {
        let Some(library) = &self.library else {
            return Vec::new();
        };
        let known = self.orders.iter().find(|order| order.language == language);
        let fonts = if let Some(order) = known {
            order.fonts
        } else {
            let Some(fonts) = library.order(language.as_deref()) else {
                return Vec::new();
            };
            self.orders.push(Order { language, fonts });
            fonts
        };
        library.files_with(fonts, ch)
    }
}

// The name of the language of `tag` in the tables of fontconfig, which tell
// the written forms of Chinese apart by country.
fn language_of_fonts(tag: &str) -> &str {
    match HanRegion::of_language(tag) {
        Some(HanRegion::MainlandChina) => "zh-cn",
        Some(HanRegion::Taiwan) => "zh-tw",
        Some(HanRegion::HongKong) => "zh-hk",
        Some(HanRegion::Japan | HanRegion::Korea) | None => tag,
    }
}

pub(super) fn faces_for(
    ch: char,
    language: Option<&str>,
) -> impl Iterator<Item = Typeface> + use<> {
    let language = language.and_then(|tag| CString::new(language_of_fonts(tag)).ok());
    fontconfig()
        .get_or_insert_with(|| Fontconfig {
            library: resolve(),
            orders: Vec::new(),
        })
        .files_with(ch, language)
        .into_iter()
        .filter_map(NumberedFont::open)
}
