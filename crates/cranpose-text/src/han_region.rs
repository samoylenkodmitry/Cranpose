/// A region that writes Han characters in strokes of its own: one character has
/// other strokes in a Japanese font than in a Chinese one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HanRegion {
    /// Simplified characters, as in mainland China and Singapore.
    MainlandChina,
    /// Traditional characters as in Taiwan.
    Taiwan,
    /// Traditional characters as in Hong Kong and Macau.
    HongKong,
    /// The characters of Japanese.
    Japan,
    /// The characters of Korean.
    Korea,
}

// What a subtag of a language tag says of the Han characters of its text, a
// bit each.
const JAPANESE: u8 = 1;
const KOREAN: u8 = 1 << 1;
const HANS: u8 = 1 << 2;
const HANT: u8 = 1 << 3;
const CHINESE: u8 = 1 << 4;
const HONG_KONG: u8 = 1 << 5;
const TAIWAN: u8 = 1 << 6;

const SUBTAGS: [(&str, u8); 11] = [
    ("ja", JAPANESE),
    ("Jpan", JAPANESE),
    ("ko", KOREAN),
    ("Kore", KOREAN),
    ("zh", CHINESE),
    ("yue", CHINESE | HONG_KONG),
    ("Hans", HANS),
    ("Hant", HANT),
    ("HK", HONG_KONG),
    ("MO", HONG_KONG),
    ("TW", TAIWAN),
];

impl HanRegion {
    /// The region whose strokes text in the language of the BCP 47 tag `tag`
    /// takes, `None` for a language that writes no Han characters.
    pub fn of_language(tag: &str) -> Option<Self> {
        if !may_write_han(tag) {
            return None;
        }
        let mut said = 0;
        for subtag in tag.split(['-', '_']) {
            for (name, says) in SUBTAGS {
                if subtag.eq_ignore_ascii_case(name) {
                    said |= says;
                }
            }
        }
        if said & JAPANESE != 0 {
            Some(Self::Japan)
        } else if said & KOREAN != 0 {
            Some(Self::Korea)
        } else if said & HANS != 0 {
            Some(Self::MainlandChina)
        } else if said & (CHINESE | HANT) == 0 {
            None
        } else if said & HONG_KONG != 0 {
            Some(Self::HongKong)
        } else if said & (HANT | TAIWAN) != 0 {
            Some(Self::Taiwan)
        } else {
            Some(Self::MainlandChina)
        }
    }
}

// Whether text in the language of the BCP 47 tag `tag` may hold Han
// characters: of the languages with a code of two letters, only Japanese,
// Korean and Chinese do. Most text has such a code of another language.
#[inline]
pub(crate) fn may_write_han(tag: &str) -> bool {
    let [first, second, rest @ ..] = tag.as_bytes() else {
        return true;
    };
    // Bit 5 tells a small letter from a capital.
    matches!(&[first | 1 << 5, second | 1 << 5], b"ja" | b"ko" | b"zh")
        || !matches!(rest, [] | [b'-' | b'_', ..])
}
