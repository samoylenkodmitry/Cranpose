//! The regions that write Han characters, each in strokes of its own.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum HanRegion {
    Japan,
    Korea,
    MainlandChina,
    Taiwan,
    HongKong,
}

impl HanRegion {
    // The region of text in the language of the BCP 47 tag `tag`; `None` for a
    // language that writes no Han characters.
    pub(super) fn of_language(tag: &str) -> Option<Self> {
        let mut subtags = tag.split(['-', '_']);
        let language = subtags.next()?.to_ascii_lowercase();
        let has = |wanted: &[&str]| {
            tag.split(['-', '_'])
                .skip(1)
                .any(|subtag| wanted.iter().any(|name| subtag.eq_ignore_ascii_case(name)))
        };
        match language.as_str() {
            "ja" => Some(Self::Japan),
            "ko" => Some(Self::Korea),
            "zh" if has(&["Hans"]) => Some(Self::MainlandChina),
            "zh" | "yue" if has(&["HK", "MO"]) => Some(Self::HongKong),
            "zh" if has(&["Hant", "TW"]) => Some(Self::Taiwan),
            "zh" => Some(Self::MainlandChina),
            "yue" => Some(Self::HongKong),
            _ => None,
        }
    }
}
