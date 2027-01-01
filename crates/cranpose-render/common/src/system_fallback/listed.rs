//! The fonts of systems that name none for a character: Windows, and Android
//! before 10. Both keep the names of their font files from version to version.

use std::path::PathBuf;

use cranpose_text::Typeface;

use super::{han_region::HanRegion, numbered_font::NumberedFont};

// The first and the last character of a block.
type Block = (u32, u32);

// The fonts of some blocks of characters, the first preferred.
type Listed = (&'static [Block], &'static [&'static str]);

// Han characters, the kana, Hangul, and the punctuation and wide forms beside
// them.
const EAST_ASIAN: [Block; 8] = [
    (0x1100, 0x11FF),
    (0x2E80, 0x31FF),
    (0x3200, 0x9FFF),
    (0xA960, 0xA97F),
    (0xAC00, 0xD7FF),
    (0xF900, 0xFAFF),
    (0xFE30, 0xFFEF),
    (0x20000, 0x3FFFF),
];

#[cfg(target_os = "windows")]
const LISTED: [Listed; 21] = [
    (
        &[
            (0x0590, 0x077F),
            (0x08A0, 0x08FF),
            (0xFB13, 0xFDFF),
            (0xFE70, 0xFEFF),
        ],
        &["segoeui.ttf", "tahoma.ttf"],
    ),
    (&[(0x0700, 0x074F)], &["seguihis.ttf", "estre.ttf"]),
    (&[(0x0780, 0x07BF)], &["mvboli.ttf"]),
    (
        &[(0x0900, 0x0DFF), (0xA8E0, 0xA8FF)],
        &["Nirmala.ttc", "nirmala.ttf"],
    ),
    (
        &[(0x0E00, 0x0EFF), (0x1780, 0x17FF), (0x19E0, 0x1A1F)],
        &["leelawui.ttf", "tahoma.ttf"],
    ),
    (&[(0x0F00, 0x0FFF)], &["himalaya.ttf"]),
    (
        &[(0x1000, 0x109F), (0xA9E0, 0xA9FF), (0xAA60, 0xAA7F)],
        &["mmrtext.ttf"],
    ),
    (
        &[(0x0530, 0x058F), (0x10A0, 0x10FF), (0x2D00, 0x2D2F)],
        &["segoeui.ttf", "sylfaen.ttf"],
    ),
    (
        &[
            (0x1100, 0x11FF),
            (0x3130, 0x318F),
            (0xA960, 0xA97F),
            (0xAC00, 0xD7FF),
        ],
        &["malgun.ttf"],
    ),
    (
        &[
            (0x07C0, 0x07FF),
            (0x1200, 0x139F),
            (0x2D30, 0x2DDF),
            (0xA500, 0xA63F),
            (0xAB00, 0xAB2F),
        ],
        &["ebrima.ttf"],
    ),
    (
        &[(0x13A0, 0x167F), (0x18B0, 0x18FF), (0xAB70, 0xABBF)],
        &["gadugi.ttf"],
    ),
    (&[(0x1680, 0x16FF), (0x10000, 0x13FFF)], &["seguihis.ttf"]),
    (&[(0x1800, 0x18AF)], &["monbaiti.ttf"]),
    (&[(0x1950, 0x197F)], &["taile.ttf"]),
    (&[(0x1980, 0x19DF)], &["ntailu.ttf"]),
    (&[(0xA000, 0xA4CF)], &["msyi.ttf"]),
    (&[(0xA840, 0xA87F)], &["phagspa.ttf"]),
    (&[(0xA980, 0xA9DF)], &["javatext.ttf"]),
    (
        &[(0x1D400, 0x1D7FF), (0x1EE00, 0x1EEFF), (0x2A00, 0x2AFF)],
        &["cambria.ttc"],
    ),
    (&[(0x1F000, 0x1FAFF)], &["seguiemj.ttf"]),
    (&[(0x20000, 0x3FFFF)], &["simsunb.ttf", "mingliub.ttc"]),
];

// The fonts of everything else, and for what the fonts of a block lack.
#[cfg(target_os = "windows")]
const OTHERS: [&str; 4] = ["segoeui.ttf", "seguisym.ttf", "cambria.ttc", "seguihis.ttf"];

#[cfg(target_os = "android")]
const LISTED: [Listed; 24] = [
    (
        &[(0x0530, 0x058F), (0xFB13, 0xFB17)],
        &["NotoSansArmenian-Regular"],
    ),
    (
        &[(0x0590, 0x05FF), (0xFB1D, 0xFB4F)],
        &["NotoSansHebrew-Regular"],
    ),
    (
        &[
            (0x0600, 0x06FF),
            (0x0750, 0x077F),
            (0x08A0, 0x08FF),
            (0xFB50, 0xFDFF),
            (0xFE70, 0xFEFF),
        ],
        &["NotoNaskhArabic-Regular"],
    ),
    (&[(0x0780, 0x07BF)], &["NotoSansThaana-Regular"]),
    (
        &[(0x0900, 0x097F), (0xA8E0, 0xA8FF)],
        &["NotoSansDevanagari-Regular"],
    ),
    (&[(0x0980, 0x09FF)], &["NotoSansBengali-Regular"]),
    (&[(0x0A00, 0x0A7F)], &["NotoSansGurmukhi-Regular"]),
    (&[(0x0A80, 0x0AFF)], &["NotoSansGujarati-Regular"]),
    (&[(0x0B00, 0x0B7F)], &["NotoSansOriya-Regular"]),
    (&[(0x0B80, 0x0BFF)], &["NotoSansTamil-Regular"]),
    (&[(0x0C00, 0x0C7F)], &["NotoSansTelugu-Regular"]),
    (&[(0x0C80, 0x0CFF)], &["NotoSansKannada-Regular"]),
    (&[(0x0D00, 0x0D7F)], &["NotoSansMalayalam-Regular"]),
    (&[(0x0D80, 0x0DFF)], &["NotoSansSinhala-Regular"]),
    (&[(0x0E00, 0x0E7F)], &["NotoSansThai-Regular"]),
    (&[(0x0E80, 0x0EFF)], &["NotoSansLao-Regular"]),
    (&[(0x0F00, 0x0FFF)], &["NotoSansTibetan-Regular"]),
    (
        &[(0x1000, 0x109F), (0xA9E0, 0xA9FF), (0xAA60, 0xAA7F)],
        &["NotoSansMyanmar-Regular"],
    ),
    (
        &[(0x10A0, 0x10FF), (0x2D00, 0x2D2F)],
        &["NotoSansGeorgian-Regular"],
    ),
    (
        &[(0x1200, 0x139F), (0x2D80, 0x2DDF), (0xAB00, 0xAB2F)],
        &["NotoSansEthiopic-Regular"],
    ),
    (
        &[(0x13A0, 0x13FF), (0xAB70, 0xABBF)],
        &["NotoSansCherokee-Regular"],
    ),
    (
        &[(0x1400, 0x167F), (0x18B0, 0x18FF)],
        &["NotoSansCanadianAboriginal-Regular"],
    ),
    (
        &[(0x1780, 0x17FF), (0x19E0, 0x19FF)],
        &["NotoSansKhmer-VF", "NotoSansKhmer-Regular"],
    ),
    (&[(0x1F000, 0x1FAFF)], &["NotoColorEmoji"]),
];

#[cfg(target_os = "android")]
const OTHERS: [&str; 3] = [
    "Roboto-Regular",
    "NotoSansSymbols-Regular-Subsetted",
    "NotoSansSymbols-Regular-Subsetted2",
];

// The files of Han characters for text of `region`, its own first.
#[cfg(target_os = "windows")]
fn east_asian(region: Option<HanRegion>) -> Vec<NumberedFont> {
    let own = match region {
        Some(HanRegion::Japan) => "YuGothR.ttc",
        Some(HanRegion::Korea) => "malgun.ttf",
        Some(HanRegion::Taiwan | HanRegion::HongKong) => "msjh.ttc",
        Some(HanRegion::MainlandChina) | None => "msyh.ttc",
    };
    [own, "msyh.ttc", "YuGothR.ttc", "msgothic.ttc", "simsun.ttc"]
        .into_iter()
        .map(|name| file(name, 0))
        .collect()
}

#[cfg(target_os = "android")]
fn east_asian(region: Option<HanRegion>) -> Vec<NumberedFont> {
    let index = match region {
        Some(HanRegion::Japan) => 0,
        Some(HanRegion::Korea) => 1,
        Some(HanRegion::MainlandChina) | None => 2,
        Some(HanRegion::Taiwan | HanRegion::HongKong) => 3,
    };
    vec![NumberedFont {
        path: "/system/fonts/NotoSansCJK-Regular.ttc".into(),
        index,
    }]
}

#[cfg(target_os = "windows")]
fn file(name: &str, index: u32) -> NumberedFont {
    let windows = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    NumberedFont {
        path: PathBuf::from(windows).join("Fonts").join(name),
        index,
    }
}

#[cfg(target_os = "windows")]
fn files(name: &str) -> impl Iterator<Item = NumberedFont> {
    // Cambria Math is the second font of Cambria's file.
    std::iter::once(file(name, u32::from(name == "cambria.ttc")))
}

#[cfg(target_os = "android")]
fn files(name: &str) -> impl Iterator<Item = NumberedFont> {
    ["ttf", "otf"]
        .map(|kind| NumberedFont {
            path: PathBuf::from(format!("/system/fonts/{name}.{kind}")),
            index: 0,
        })
        .into_iter()
}

fn has(blocks: &[Block], ch: char) -> bool {
    let code = u32::from(ch);
    blocks
        .iter()
        .any(|&(first, last)| (first..=last).contains(&code))
}

pub(super) fn faces_for(
    ch: char,
    language: Option<&str>,
) -> impl Iterator<Item = Typeface> + use<> {
    let east_asian = has(&EAST_ASIAN, ch).then(|| {
        let language = language.map(str::to_owned).or_else(sys_locale::get_locale);
        east_asian(language.as_deref().and_then(HanRegion::of_language))
    });
    LISTED
        .into_iter()
        .filter(move |(blocks, _)| has(blocks, ch))
        .flat_map(|(_, names)| names)
        .copied()
        .flat_map(files)
        .chain(east_asian.into_iter().flatten())
        .chain(OTHERS.into_iter().flat_map(files))
        .filter_map(NumberedFont::open)
}
