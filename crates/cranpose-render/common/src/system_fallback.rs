//! On-demand platform fallback fonts for scripts missing from an app's own
//! typefaces.
//!
//! Nothing here runs at startup or for characters covered by the app's own
//! fonts. When layout encounters an unmapped character, its Unicode script
//! bucket is looked up at most once per process and the matching OS font file
//! is installed through [`crate::installed_fonts`].

use std::{
    path::Path,
    sync::atomic::{AtomicU32, Ordering},
};

use cranpose_text::Typeface;

use crate::{font_source::read_font_file, installed_fonts::install_fallback_face};

// Bitmask of script buckets already probed in this process.
static PROBED_BUCKETS: AtomicU32 = AtomicU32::new(0);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
enum ScriptBucket {
    Math = 0,
    Symbols = 1,
    Arabic = 2,
    Hebrew = 3,
    Georgian = 4,
    Armenian = 5,
    Devanagari = 6,
    Thai = 7,
    Hangul = 8,
    Kana = 9,
    Han = 10,
    General = 11,
}

impl ScriptBucket {
    const fn bit(self) -> u32 {
        1_u32 << (self as u8)
    }

    const fn of(ch: char) -> Self {
        match ch as u32 {
            0x1D400..=0x1D7FF
            | 0x1EE00..=0x1EEFF
            | 0x2100..=0x214F
            | 0x2200..=0x22FF
            | 0x27C0..=0x27EF
            | 0x2980..=0x2AFF => Self::Math,
            0x2000..=0x20FF
            | 0x2150..=0x21FF
            | 0x2300..=0x27BF
            | 0x27F0..=0x297F
            | 0x2B00..=0x2BFF
            | 0x1F100..=0x1F1FF => Self::Symbols,
            0x0600..=0x06FF
            | 0x0750..=0x077F
            | 0x08A0..=0x08FF
            | 0xFB50..=0xFDFF
            | 0xFE70..=0xFEFF => Self::Arabic,
            0x0590..=0x05FF | 0xFB1D..=0xFB4F => Self::Hebrew,
            0x10A0..=0x10FF | 0x1C90..=0x1CBF | 0x2D00..=0x2D2F => Self::Georgian,
            0x0530..=0x058F | 0xFB13..=0xFB17 => Self::Armenian,
            0x0900..=0x097F | 0xA8E0..=0xA8FF => Self::Devanagari,
            0x0E00..=0x0E7F => Self::Thai,
            0x1100..=0x11FF | 0x3130..=0x318F | 0xAC00..=0xD7AF => Self::Hangul,
            0x3000..=0x30FF | 0x31F0..=0x31FF | 0xFF00..=0xFFEF => Self::Kana,
            0x2E80..=0x2EFF | 0x3400..=0x9FFF | 0xF900..=0xFAFF | 0x20000..=0x2FFFF => Self::Han,
            _ => Self::General,
        }
    }
}

/// Lazily loads and installs an OS system fallback font covering `ch` if its
/// script bucket has not yet been probed in this process.
///
/// Platforms without a host font filesystem (such as web and CranOS) are a
/// fast no-op.
pub fn load_system_fallback_for(ch: char) {
    let bucket = ScriptBucket::of(ch);
    let bit = bucket.bit();
    if (PROBED_BUCKETS.load(Ordering::Relaxed) & bit) != 0 {
        return;
    }
    if (PROBED_BUCKETS.fetch_or(bit, Ordering::AcqRel) & bit) != 0 {
        return;
    }
    probe_candidates(candidate_paths(bucket), ch);
}

fn probe_candidates(paths: &[&str], ch: char) {
    for candidate in paths {
        let path = Path::new(candidate);
        if !path.is_file() {
            continue;
        }
        let Ok(bytes) = read_font_file(path) else {
            continue;
        };
        let Ok(face) = Typeface::from_bytes(bytes) else {
            continue;
        };
        let covers = face.covers(ch);
        let _ = install_fallback_face(face);
        if covers {
            return;
        }
    }
}

#[cfg(target_os = "macos")]
const fn candidate_paths(bucket: ScriptBucket) -> &'static [&'static str] {
    match bucket {
        ScriptBucket::Math => &[
            "/System/Library/Fonts/Supplemental/STIXTwoMath.otf",
            "/System/Library/Fonts/Apple Symbols.ttf",
        ],
        ScriptBucket::Symbols => &[
            "/System/Library/Fonts/Apple Symbols.ttf",
            "/System/Library/Fonts/Supplemental/STIXTwoMath.otf",
            "/System/Library/Fonts/SFNS.ttf",
        ],
        ScriptBucket::Arabic => &["/System/Library/Fonts/SFArabic.ttf"],
        ScriptBucket::Hebrew => &["/System/Library/Fonts/SFHebrew.ttf"],
        ScriptBucket::Georgian => &["/System/Library/Fonts/SFGeorgian.ttf"],
        ScriptBucket::Armenian => &[
            "/System/Library/Fonts/SFArmenian.ttf",
            "/System/Library/Fonts/NotoSansArmenian.ttc",
        ],
        ScriptBucket::Devanagari => &[
            "/System/Library/Fonts/Supplemental/Devanagari Sangam MN.ttc",
            "/System/Library/Fonts/SFIndia.ttc",
        ],
        ScriptBucket::Thai => &[
            "/System/Library/Fonts/Thonburi.ttc",
            "/System/Library/Fonts/ThonburiUI.ttc",
        ],
        ScriptBucket::Hangul => &[
            "/System/Library/Fonts/Supplemental/AppleGothic.ttf",
            "/System/Library/Fonts/AppleSDGothicNeo.ttc",
        ],
        ScriptBucket::Kana => &[
            "/System/Library/Fonts/CJKSymbolsFallback.ttc",
            "/System/Library/Fonts/Hiragino Sans GB.ttc",
        ],
        ScriptBucket::Han => &[
            "/System/Library/Fonts/Hiragino Sans GB.ttc",
            "/System/Library/Fonts/PingFang.ttc",
        ],
        ScriptBucket::General => &[
            "/System/Library/Fonts/SFNS.ttf",
            "/System/Library/Fonts/Apple Symbols.ttf",
        ],
    }
}

#[cfg(any(target_os = "ios", target_os = "watchos"))]
const fn candidate_paths(bucket: ScriptBucket) -> &'static [&'static str] {
    match bucket {
        ScriptBucket::Math => &[
            "/System/Library/Fonts/UnicodeSupport/STIXTwoMath.otf",
            "/System/Library/Fonts/CoreAddition/STIXGeneral.otf",
            "/System/Library/Fonts/Core/AppleSymbols.ttf",
        ],
        ScriptBucket::Symbols => &[
            "/System/Library/Fonts/Core/AppleSymbols.ttf",
            "/System/Library/Fonts/Core/SFUI.ttf",
            "/System/Library/Fonts/UnicodeSupport/STIXTwoMath.otf",
        ],
        ScriptBucket::Arabic => &[
            "/System/Library/Fonts/Core/SFArabic.ttf",
            "/System/Library/Fonts/Core/GeezaPro.ttc",
        ],
        ScriptBucket::Hebrew => &[
            "/System/Library/Fonts/Core/SFHebrew.ttf",
            "/System/Library/Fonts/Core/ArialHB.ttc",
        ],
        ScriptBucket::Georgian => &["/System/Library/Fonts/Core/SFGeorgian.ttf"],
        ScriptBucket::Armenian => &[
            "/System/Library/Fonts/Core/SFArmenian.ttf",
            "/System/Library/Fonts/Core/NotoSansArmenian.ttc",
        ],
        ScriptBucket::Devanagari => &[
            "/System/Library/Fonts/LanguageSupport/Kohinoor.ttc",
            "/System/Library/Fonts/Core/SFIndia.ttc",
            "/System/Library/Fonts/AppFonts/DevanagariSangamMN.ttc",
        ],
        ScriptBucket::Thai => &[
            "/System/Library/Fonts/Core/ThonburiUI.ttc",
            "/System/Library/Fonts/Core/Thonburi.ttc",
        ],
        ScriptBucket::Hangul => &[
            "/System/Library/Fonts/AppFonts/AppleGothic.otf",
            "/System/Library/Fonts/Core/AppleSDGothicNeo.ttc",
        ],
        ScriptBucket::Kana => &[
            "/System/Library/Fonts/Core/CJKSymbolsFallback.ttc",
            "/System/Library/Fonts/CoreUI/HiraginoMaruGothProN.ttc",
        ],
        ScriptBucket::Han => &[
            "/System/Library/Fonts/CoreUI/HiraginoMaruGothProN.ttc",
            "/System/Library/Fonts/Core/HiraginoKakuGothic.ttc",
        ],
        ScriptBucket::General => &[
            "/System/Library/Fonts/Core/SFUI.ttf",
            "/System/Library/Fonts/Core/AppleSymbols.ttf",
        ],
    }
}

#[cfg(target_os = "android")]
const fn candidate_paths(bucket: ScriptBucket) -> &'static [&'static str] {
    match bucket {
        ScriptBucket::Math => &[
            "/system/fonts/NotoSansMath-Regular.ttf",
            "/system/fonts/NotoSansSymbols-Regular-Subsetted.ttf",
            "/system/fonts/NotoSansSymbols-Regular-Subsetted2.ttf",
        ],
        ScriptBucket::Symbols => &[
            "/system/fonts/NotoSansSymbols-Regular-Subsetted.ttf",
            "/system/fonts/NotoSansSymbols-Regular-Subsetted2.ttf",
            "/system/fonts/NotoSansMath-Regular.ttf",
        ],
        ScriptBucket::Arabic => &["/system/fonts/NotoNaskhArabic-Regular.ttf"],
        ScriptBucket::Hebrew => &["/system/fonts/NotoSansHebrew-Regular.ttf"],
        ScriptBucket::Georgian => &[
            "/system/fonts/NotoSansGeorgian-VF.ttf",
            "/system/fonts/NotoSansGeorgian-Regular.ttf",
        ],
        ScriptBucket::Armenian => &[
            "/system/fonts/NotoSansArmenian-VF.ttf",
            "/system/fonts/NotoSansArmenian-Regular.ttf",
        ],
        ScriptBucket::Devanagari => &[
            "/system/fonts/NotoSansDevanagari-VF.ttf",
            "/system/fonts/NotoSansDevanagari-Regular.ttf",
        ],
        ScriptBucket::Thai => &["/system/fonts/NotoSansThai-Regular.ttf"],
        ScriptBucket::Hangul | ScriptBucket::Kana | ScriptBucket::Han => {
            &["/system/fonts/NotoSansCJK-Regular.ttc"]
        }
        ScriptBucket::General => &[
            "/system/fonts/Roboto-Regular.ttf",
            "/system/fonts/NotoSansSymbols-Regular-Subsetted2.ttf",
        ],
    }
}

#[cfg(target_os = "linux")]
const fn candidate_paths(bucket: ScriptBucket) -> &'static [&'static str] {
    match bucket {
        ScriptBucket::Math => &[
            "/usr/share/fonts/noto/NotoSansMath-Regular.ttf",
            "/usr/share/fonts/truetype/noto/NotoSansMath-Regular.ttf",
            "/usr/share/fonts/TTF/DejaVuMathTeXGyre.ttf",
            "/usr/share/fonts/TTF/DejaVuSans.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        ],
        ScriptBucket::Symbols => &[
            "/usr/share/fonts/noto/NotoSansSymbols-Regular.ttf",
            "/usr/share/fonts/noto/NotoSansSymbols2-Regular.ttf",
            "/usr/share/fonts/truetype/noto/NotoSansSymbols-Regular.ttf",
            "/usr/share/fonts/truetype/noto/NotoSansSymbols2-Regular.ttf",
            "/usr/share/fonts/TTF/DejaVuSans.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        ],
        ScriptBucket::Arabic => &[
            "/usr/share/fonts/noto/NotoNaskhArabic-Regular.ttf",
            "/usr/share/fonts/truetype/noto/NotoNaskhArabic-Regular.ttf",
            "/usr/share/fonts/noto/NotoSansArabic-Regular.ttf",
            "/usr/share/fonts/truetype/noto/NotoSansArabic-Regular.ttf",
            "/usr/share/fonts/TTF/DejaVuSans.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        ],
        ScriptBucket::Hebrew => &[
            "/usr/share/fonts/noto/NotoSansHebrew-Regular.ttf",
            "/usr/share/fonts/truetype/noto/NotoSansHebrew-Regular.ttf",
            "/usr/share/fonts/TTF/DejaVuSans.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        ],
        ScriptBucket::Georgian => &[
            "/usr/share/fonts/noto/NotoSansGeorgian-Regular.ttf",
            "/usr/share/fonts/truetype/noto/NotoSansGeorgian-Regular.ttf",
            "/usr/share/fonts/TTF/DejaVuSans.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        ],
        ScriptBucket::Armenian => &[
            "/usr/share/fonts/noto/NotoSansArmenian-Regular.ttf",
            "/usr/share/fonts/truetype/noto/NotoSansArmenian-Regular.ttf",
            "/usr/share/fonts/TTF/DejaVuSans.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        ],
        ScriptBucket::Devanagari => &[
            "/usr/share/fonts/noto/NotoSansDevanagari-Regular.ttf",
            "/usr/share/fonts/truetype/noto/NotoSansDevanagari-Regular.ttf",
        ],
        ScriptBucket::Thai => &[
            "/usr/share/fonts/noto/NotoSansThai-Regular.ttf",
            "/usr/share/fonts/truetype/noto/NotoSansThai-Regular.ttf",
        ],
        ScriptBucket::Hangul | ScriptBucket::Kana | ScriptBucket::Han => &[
            "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
        ],
        ScriptBucket::General => &[
            "/usr/share/fonts/TTF/DejaVuSans.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
            "/usr/share/fonts/noto/NotoSans-Regular.ttf",
            "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
        ],
    }
}

#[cfg(target_os = "windows")]
const fn candidate_paths(bucket: ScriptBucket) -> &'static [&'static str] {
    match bucket {
        ScriptBucket::Math => &[
            r"C:\Windows\Fonts\cambria.ttc",
            r"C:\Windows\Fonts\seguisym.ttf",
        ],
        ScriptBucket::Symbols => &[
            r"C:\Windows\Fonts\seguisym.ttf",
            r"C:\Windows\Fonts\segoeui.ttf",
        ],
        ScriptBucket::Arabic | ScriptBucket::Hebrew => &[
            r"C:\Windows\Fonts\segoeui.ttf",
            r"C:\Windows\Fonts\tahoma.ttf",
        ],
        ScriptBucket::Georgian | ScriptBucket::Armenian => &[
            r"C:\Windows\Fonts\sylfaen.ttf",
            r"C:\Windows\Fonts\segoeui.ttf",
        ],
        ScriptBucket::Devanagari => &[r"C:\Windows\Fonts\nirmala.ttf"],
        ScriptBucket::Thai => &[
            r"C:\Windows\Fonts\leelawui.ttf",
            r"C:\Windows\Fonts\tahoma.ttf",
        ],
        ScriptBucket::Hangul => &[r"C:\Windows\Fonts\malgun.ttf"],
        ScriptBucket::Kana => &[
            r"C:\Windows\Fonts\YuGothR.ttc",
            r"C:\Windows\Fonts\meiryo.ttc",
            r"C:\Windows\Fonts\msyh.ttc",
        ],
        ScriptBucket::Han => &[
            r"C:\Windows\Fonts\msyh.ttc",
            r"C:\Windows\Fonts\YuGothR.ttc",
        ],
        ScriptBucket::General => &[
            r"C:\Windows\Fonts\segoeui.ttf",
            r"C:\Windows\Fonts\arial.ttf",
        ],
    }
}

#[cfg(not(any(
    target_os = "macos",
    target_os = "ios",
    target_os = "watchos",
    target_os = "android",
    target_os = "linux",
    target_os = "windows"
)))]
const fn candidate_paths(_bucket: ScriptBucket) -> &'static [&'static str] {
    &[]
}
