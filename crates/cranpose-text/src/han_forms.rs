use read_fonts::{TableProvider, model::Font};

use crate::han_region::HanRegion;

// The forms Han characters take in the regions that write them, a bit each:
// one character has other strokes in a Japanese font than in a Chinese one.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct HanForms(u8);

impl HanForms {
    pub(crate) const NONE: Self = Self(0);
    const SIMPLIFIED: Self = Self(1);
    const TRADITIONAL: Self = Self(1 << 1);
    const HONG_KONG: Self = Self(1 << 2);
    const JAPANESE: Self = Self(1 << 3);
    const KOREAN: Self = Self(1 << 4);

    // The forms text in the language of the BCP 47 tag `tag` takes, none for
    // a language that writes no Han characters.
    pub(crate) fn of_language(tag: &str) -> Self {
        match HanRegion::of_language(tag) {
            None => Self::NONE,
            Some(HanRegion::MainlandChina) => Self::SIMPLIFIED,
            Some(HanRegion::Taiwan) => Self::TRADITIONAL,
            Some(HanRegion::HongKong) => Self::HONG_KONG,
            Some(HanRegion::Japan) => Self::JAPANESE,
            Some(HanRegion::Korea) => Self::KOREAN,
        }
    }

    // The forms `font`, with the family names `families`, draws: those of its
    // design languages, else those its name ends with, as in Noto Sans TC,
    // else those of the one Han code page it declares.
    pub(crate) fn of_font(font: &Font, families: &[String]) -> Self {
        let tables = font.tables();
        let meta = (&tables).meta().ok();
        let mut forms = meta
            .and_then(|meta| design_languages(meta.offset_data().as_bytes()))
            .map_or(Self::NONE, Self::of_design_languages);
        if forms.is_none() {
            for name in families {
                forms = forms.union(Self::of_family_name(name));
            }
        }
        if forms.is_none()
            && let Ok(os2) = (&tables).os2()
        {
            forms = Self::of_code_pages(os2.ul_code_page_range_1().unwrap_or(0));
        }
        forms
    }

    // How well a font of these forms suits text of the forms `wanted`: 2 for
    // the forms themselves, 1 for the other traditional ones, 0 for others.
    pub(crate) fn suits(self, wanted: Self) -> u8 {
        let traditional = Self::TRADITIONAL.union(Self::HONG_KONG);
        if self.shares(wanted) {
            2
        } else {
            u8::from(traditional.shares(wanted) && traditional.shares(self))
        }
    }

    pub(crate) fn is_none(self) -> bool {
        self == Self::NONE
    }

    fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    fn shares(self, other: Self) -> bool {
        self.0 & other.0 != 0
    }

    fn of_design_languages(tags: &str) -> Self {
        let mut forms = Self::NONE;
        for tag in tags.split(',') {
            forms = forms.union(Self::of_language(tag.trim_ascii()));
        }
        forms
    }

    fn of_family_name(name: &str) -> Self {
        let Some(region) = name.as_bytes().last_chunk::<3>() else {
            return Self::NONE;
        };
        match region {
            b" SC" | b" CN" => Self::SIMPLIFIED,
            b" TC" | b" TW" => Self::TRADITIONAL,
            b" HK" => Self::HONG_KONG,
            b" JP" => Self::JAPANESE,
            b" KR" => Self::KOREAN,
            _ => Self::NONE,
        }
    }

    // The forms of the one Han code page in `pages`, whose bits 17 to 21 are
    // JIS, simplified Chinese, Korean Wansung, traditional Chinese and Korean
    // Johab.
    fn of_code_pages(pages: u32) -> Self {
        match pages >> 17 & 0b1_1111 {
            0b0_0001 => Self::JAPANESE,
            0b0_0010 => Self::SIMPLIFIED,
            0b0_0100 | 0b1_0000 | 0b1_0100 => Self::KOREAN,
            0b0_1000 => Self::TRADITIONAL,
            _ => Self::NONE,
        }
    }
}

// The design languages the `meta` table `meta` states: language tags with
// commas between them. Read here, as nothing else reads the table.
fn design_languages(meta: &[u8]) -> Option<&str> {
    const HEADER: usize = 16;
    let (maps, _) = meta.get(HEADER..)?.as_chunks::<12>();
    let dlng = maps.iter().find(|map| map.starts_with(b"dlng"))?;
    let word = |at: usize| {
        let bytes = dlng.get(at..at + 4)?.first_chunk()?;
        usize::try_from(u32::from_be_bytes(*bytes)).ok()
    };
    let start = word(4)?;
    let end = start.checked_add(word(8)?)?;
    std::str::from_utf8(meta.get(start..end)?).ok()
}

// Whether the form of `ch` depends on the region that writes it: Han
// characters, and the kana, Hangul, letters and punctuation set among them.
pub(crate) fn takes_han_forms(ch: char) -> bool {
    matches!(ch,
        '\u{1100}'..='\u{11FF}'
        | '\u{2E80}'..='\u{A4CF}'
        | '\u{A960}'..='\u{A97F}'
        | '\u{AC00}'..='\u{D7FF}'
        | '\u{F900}'..='\u{FAFF}'
        | '\u{FE30}'..='\u{FE4F}'
        | '\u{FF00}'..='\u{FFEF}'
        | '\u{20000}'..='\u{3FFFF}')
}
