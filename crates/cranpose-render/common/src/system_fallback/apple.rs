//! CoreText, which names the font that an Apple system draws a character with.
#![expect(unsafe_code, reason = "CoreText is a C library")]

use std::sync::OnceLock;

use cranpose_text::Typeface;
use objc2_core_foundation::{CFRange, CFRetained, CFString, CFURL};
use objc2_core_text::{CTFont, CTFontUIFontType, kCTFontURLAttribute};

use super::system_font::SystemFont;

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
    let named = named_for(ch, language);
    named.and_then(|font| font.face()).into_iter().chain(
        std::iter::once_with(readable_han)
            .flatten()
            .filter_map(SystemFont::face),
    )
}

// The font that the system draws `ch` with in text of `language`, or in the
// user's own language.
fn named_for(ch: char, language: Option<&str>) -> Option<SystemFont> {
    let text = CFString::from_str(ch.encode_utf8(&mut [0; 4]));
    let language = language.map(CFString::from_str);
    let whole = CFRange {
        location: 0,
        length: text.length(),
    };
    // SAFETY: the function only reads its arguments.
    let own = unsafe { CTFont::new_ui_font_for_language(CTFontUIFontType::System, SIZE, None) }?;
    // SAFETY: the range lies within the text.
    let font = unsafe { own.for_string_with_language(&text, whole, language.as_deref()) };
    system_font(&font).filter(|font| font.place != LAST_RESORT)
}

fn readable_han() -> &'static [SystemFont] {
    static FOUND: OnceLock<Vec<SystemFont>> = OnceLock::new();
    FOUND.get_or_init(|| {
        READABLE_HAN
            .into_iter()
            .filter_map(|name| {
                // SAFETY: a null matrix stands for the identity.
                let font: CFRetained<CTFont> =
                    unsafe { CTFont::with_name(&CFString::from_str(name), SIZE, std::ptr::null()) };
                // Another font takes the place of a missing one.
                system_font(&font).filter(|font| font.place == name)
            })
            .collect()
    })
}

fn system_font(font: &CTFont) -> Option<SystemFont> {
    // SAFETY: the function only reads the font.
    let name = unsafe { font.post_script_name() };
    // SAFETY: the constant is a string of CoreText's own.
    let url = unsafe { font.attribute(kCTFontURLAttribute) }?;
    Some(SystemFont {
        path: url.downcast_ref::<CFURL>()?.to_file_path()?,
        place: name.to_string(),
    })
}
