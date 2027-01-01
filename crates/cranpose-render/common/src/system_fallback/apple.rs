//! CoreText, which names the font that an Apple system draws a character with.
#![expect(unsafe_code, reason = "CoreText is a C library")]

use cranpose_text::Typeface;
use objc2_core_foundation::{CFRange, CFRetained, CFString, CFURL};
use objc2_core_text::{CTFont, CTFontUIFontType, kCTFontURLAttribute};

use crate::font_file::font_file;

// Fonts with Han characters in outlines that the text engine reads. The
// system draws Chinese with PingFang, whose outlines are in the `hvgl` table
// of Apple's own.
const READABLE_HAN: [&str; 2] = ["HiraginoSansGB-W3", "HiraginoSans-W4"];

// A name for the font of every character that no font has.
const LAST_RESORT: &str = "LastResort";

// CoreText picks a font for any size alike.
const SIZE: f64 = 17.0;

// The font of the system's own text for `ch`, then the ones in place of it
// that the text engine can read.
pub(super) fn faces_for(
    ch: char,
    language: Option<&str>,
) -> impl Iterator<Item = Typeface> + use<> {
    let language = language.map(CFString::from_str);
    let text = CFString::from_str(ch.encode_utf8(&mut [0; 4]));
    std::iter::once(None)
        .chain(READABLE_HAN.map(Some))
        .filter_map(move |name| {
            let base = match name {
                None => system_font()?,
                Some(name) => named_font(name),
            };
            face_for(&base, &text, language.as_deref())
        })
}

fn system_font() -> Option<CFRetained<CTFont>> {
    // SAFETY: the function only reads its arguments.
    unsafe { CTFont::new_ui_font_for_language(CTFontUIFontType::System, SIZE, None) }
}

fn named_font(name: &str) -> CFRetained<CTFont> {
    // SAFETY: a null matrix stands for the identity.
    unsafe { CTFont::with_name(&CFString::from_str(name), SIZE, std::ptr::null()) }
}

// The font that CoreText draws `text` with where `base` lacks it.
fn face_for(base: &CTFont, text: &CFString, language: Option<&CFString>) -> Option<Typeface> {
    let whole = CFRange {
        location: 0,
        length: text.length(),
    };
    // SAFETY: the range lies within the text.
    let font = unsafe { base.for_string_with_language(text, whole, language) };
    // SAFETY: the function only reads the font.
    let name = unsafe { font.post_script_name() }.to_string();
    if name == LAST_RESORT {
        return None;
    }
    // SAFETY: the constant is a string of CoreText's own.
    let url = unsafe { font.attribute(kCTFontURLAttribute) }?;
    let path = url.downcast_ref::<CFURL>()?.to_file_path()?;
    Typeface::from_collection_by_name(font_file(&path).ok()?, &name).ok()
}
