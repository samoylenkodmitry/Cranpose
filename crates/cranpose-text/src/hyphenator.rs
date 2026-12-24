use std::{io::Read, path::Path};

use hyphenation::{Language, Load, Standard};

/// Why a hyphenation dictionary could not be registered.
#[derive(thiserror::Error, Debug)]
pub enum HyphenationError {
    /// The locale tag names no language that has hyphenation patterns.
    #[error("no hyphenation patterns for the locale {0}")]
    UnsupportedLocale(String),
    /// The dictionary could not be read or parsed.
    #[error("hyphenation dictionary for {locale}: {message}")]
    LoadFailed {
        /// The locale tag as it was given.
        locale: String,
        /// What the dictionary loader reported.
        message: String,
    },
}

/// The hyphenation patterns of one language, compiled into an app that names
/// its constant in [`hyphenation_dictionaries`](crate::hyphenation_dictionaries).
#[derive(Clone, Copy, Debug)]
pub struct HyphenationDictionary {
    pub(crate) language: Language,
    pub(crate) patterns: &'static [u8],
}

/// Hyphenation dictionaries by language, for `Hyphens.Auto`: those compiled
/// into the app, each read the first time text in its language hyphenates,
/// and those the app registers, which come first.
#[derive(Default)]
pub struct Hyphenator {
    compiled: &'static [HyphenationDictionary],
    dictionaries: Vec<(Language, Dictionary)>,
    // The locale tags met and the index of the dictionary of each, `None` for
    // a tag of no language: every word of a text asks for its tag.
    tags: Vec<(String, Option<usize>)>,
    word: WordScores,
}

const KEPT_TAGS: usize = 16;

// What a language hyphenates by.
enum Dictionary {
    Registered(Standard),
    Compiled(Standard),
    // Neither registered nor compiled in, so it is looked for once.
    Missing,
}

impl Dictionary {
    fn patterns(&self) -> Option<&Standard> {
        match self {
            Self::Registered(patterns) | Self::Compiled(patterns) => Some(patterns),
            Self::Missing => None,
        }
    }
}

impl Hyphenator {
    /// Hyphenates text in the languages of `dictionaries`, in those of the
    /// registered dictionaries and in no other from now on. Returns whether
    /// `dictionaries` names other languages than before.
    pub fn set_dictionaries(&mut self, dictionaries: &'static [HyphenationDictionary]) -> bool {
        // One constant list may have an address for each place that names it.
        let changed = !std::ptr::eq(self.compiled, dictionaries)
            && !languages(self.compiled).eq(languages(dictionaries));
        if changed {
            self.compiled = dictionaries;
            self.dictionaries
                .retain(|(_, dictionary)| matches!(dictionary, Dictionary::Registered(_)));
            self.tags.clear();
        }
        changed
    }

    /// Registers the dictionary for the BCP 47 tag `locale` read from
    /// `reader`, in place of an earlier one.
    pub fn register_dictionary(
        &mut self,
        locale: &str,
        reader: &mut impl Read,
    ) -> Result<(), HyphenationError> {
        let language = language(locale)
            .ok_or_else(|| HyphenationError::UnsupportedLocale(locale.to_owned()))?;
        let dictionary = Standard::from_reader(language, reader).map_err(|error| {
            HyphenationError::LoadFailed {
                locale: locale.to_owned(),
                message: error.to_string(),
            }
        })?;
        let dictionary = Dictionary::Registered(dictionary);
        match self.known(language) {
            Some(index) => self.dictionaries[index].1 = dictionary,
            None => self.dictionaries.push((language, dictionary)),
        }
        Ok(())
    }

    /// Registers the dictionary for the BCP 47 tag `locale` read from the
    /// file at `path`, in place of an earlier one.
    pub fn register_dictionary_path(
        &mut self,
        locale: &str,
        path: impl AsRef<Path>,
    ) -> Result<(), HyphenationError> {
        let mut file = std::fs::File::open(path).map_err(|error| HyphenationError::LoadFailed {
            locale: locale.to_owned(),
            message: error.to_string(),
        })?;
        self.register_dictionary(locale, &mut file)
    }

    /// Appends the byte offsets inside `word` where it may end a line with a
    /// hyphen, ascending, by the dictionary of the BCP 47 tag `locale`,
    /// American English when there is none. Appends none when there is no
    /// dictionary of that language.
    pub fn break_points(&mut self, locale: Option<&str>, word: &str, points: &mut Vec<usize>) {
        let locale = locale.unwrap_or_default();
        let index = match self.tags.iter().find(|(tag, _)| tag == locale) {
            Some(&(_, index)) => index,
            None => self.look_up(locale),
        };
        if let Some(patterns) = index.and_then(|index| self.dictionaries[index].1.patterns()) {
            self.word.break_points(patterns, word, points);
        }
    }

    // Finds the dictionary of the tag `locale` and keeps it with the tag.
    #[inline(never)]
    fn look_up(&mut self, locale: &str) -> Option<usize> {
        let index = language(locale).map(|language| self.dictionary(language));
        if self.tags.len() == KEPT_TAGS {
            self.tags.clear();
        }
        self.tags.push((locale.to_owned(), index));
        index
    }

    fn known(&self, language: Language) -> Option<usize> {
        self.dictionaries
            .iter()
            .position(|(known, _)| *known == language)
    }

    // The index of the dictionary of `language`, the one compiled in when
    // none was registered.
    fn dictionary(&mut self, language: Language) -> usize {
        self.known(language).unwrap_or_else(|| {
            let compiled = self.compiled.iter().find(|one| one.language == language);
            let read = |one: &HyphenationDictionary| {
                Standard::from_reader(language, &mut { one.patterns }).ok()
            };
            let dictionary = compiled
                .and_then(read)
                .map_or(Dictionary::Missing, Dictionary::Compiled);
            self.dictionaries.push((language, dictionary));
            self.dictionaries.len() - 1
        })
    }
}

fn languages(dictionaries: &[HyphenationDictionary]) -> impl Iterator<Item = Language> {
    dictionaries.iter().map(|dictionary| dictionary.language)
}

// A soft hyphen: a word that holds one breaks at its soft hyphens alone.
const SOFT_HYPHEN: char = '\u{ad}';

// A word as the patterns read it, and how they score each place inside it:
// Knuth and Liang's algorithm, where an odd score marks a place the word may
// break. The storage goes from one word to the next.
#[derive(Default)]
struct WordScores {
    // The word in lowercase between the dots that mark its ends in the
    // patterns.
    marked: String,
    // The highest value a pattern gives each byte offset of `marked`.
    scores: Vec<u8>,
}

impl WordScores {
    // Appends the byte offsets inside `word` where `dictionary` breaks it.
    fn break_points(&mut self, dictionary: &Standard, word: &str, points: &mut Vec<usize>) {
        // Most words are ASCII, whose bytes are its characters.
        let ascii = word.is_ascii();
        if !ascii && word.contains(SOFT_HYPHEN) {
            points.extend(word.match_indices(SOFT_HYPHEN).map(|(at, _)| at));
            return;
        }
        // No break leaves fewer characters than these before it and after it.
        let (first, last) = dictionary.minima;
        let length = if ascii {
            word.len()
        } else {
            word.chars().count()
        };
        if length < (first + last).max(1) {
            return;
        }
        // The characters a break may stand before.
        let breakable = first.max(1)..=length - last.max(1);
        if ascii {
            self.mark_ascii(word);
        } else {
            self.mark(word);
        }
        let exception = dictionary.exceptions.0.get(self.lowercase());
        if exception.is_none() {
            self.score(dictionary);
        }
        let breaks_at = |lowercase: usize| match exception {
            Some(offsets) => offsets.contains(&lowercase),
            None => !self.scores[DOT.len_utf8() + lowercase].is_multiple_of(2),
        };
        if ascii {
            points.extend(breakable.filter(|&at| breaks_at(at)));
            return;
        }
        let mut lowercase = 0;
        for (index, (at, ch)) in word.char_indices().enumerate() {
            if breakable.contains(&index) && breaks_at(lowercase) {
                points.push(at);
            }
            lowercase += lowercase_of(ch).map(char::len_utf8).sum::<usize>();
        }
    }

    // Sets `marked` to the ASCII `word`.
    fn mark_ascii(&mut self, word: &str) {
        self.marked.clear();
        self.marked.push(DOT);
        self.marked.push_str(word);
        self.marked.push(DOT);
        self.marked.make_ascii_lowercase();
    }

    // Sets `marked` to `word`.
    fn mark(&mut self, word: &str) {
        self.marked.clear();
        self.marked.push(DOT);
        if word.contains('Σ') {
            // The letters around a capital sigma choose its lowercase, and
            // only a whole text's lowercase reads them.
            let word = word.replace('İ', "i");
            self.marked.push_str(&word.to_lowercase());
        } else {
            self.marked.extend(word.chars().flat_map(lowercase_of));
        }
        self.marked.push(DOT);
    }

    // The word in lowercase, without the dots.
    fn lowercase(&self) -> &str {
        self.marked
            .strip_prefix(DOT)
            .and_then(|word| word.strip_suffix(DOT))
            .unwrap_or_default()
    }

    // Scores the places of `marked` by the patterns of `dictionary`.
    fn score(&mut self, dictionary: &Standard) {
        let Self { marked, scores } = self;
        scores.clear();
        scores.resize(marked.len(), 0);
        // No pattern starts at the dot that ends the word.
        let starts = marked.strip_suffix(DOT).unwrap_or_default();
        for (start, _) in starts.char_indices() {
            for tally in dictionary.prefix_tallies(&marked.as_bytes()[start..]) {
                for locus in tally {
                    if let Some(score) = scores.get_mut(start + usize::from(locus.index)) {
                        *score = locus.value.max(*score);
                    }
                }
            }
        }
    }
}

const DOT: char = '.';

// The lowercase of `ch` in the patterns, which hold no mark over the letter
// i, as the lowercase of the capital with a dot has.
fn lowercase_of(ch: char) -> impl Iterator<Item = char> {
    ch.to_lowercase()
        .take(if ch == 'İ' { 1 } else { usize::MAX })
}

// The patterns' language of the BCP 47 tag `locale`: the tag itself when the
// patterns carry it, else its language subtag, else that language's usual
// patterns. No tag, or the undetermined `und`, means American English.
fn language(locale: &str) -> Option<Language> {
    let tag = locale.trim().replace('_', "-").to_ascii_lowercase();
    if let Some(language) = Language::try_from_code(tag.as_str()) {
        return Some(language);
    }
    let primary = tag.split('-').next().unwrap_or_default();
    Language::try_from_code(primary).or_else(|| {
        Some(match primary {
            "" | "und" | "en" => Language::EnglishUS,
            "de" => Language::German1996,
            "el" => Language::GreekMono,
            "mn" => Language::Mongolian,
            "sr" if tag.contains("latn") => Language::SerbocroatianLatin,
            "sr" => Language::SerbianCyrillic,
            "no" => Language::NorwegianBokmal,
            _ => return None,
        })
    })
}
