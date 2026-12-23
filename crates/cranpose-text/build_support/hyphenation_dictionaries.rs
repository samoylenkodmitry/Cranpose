// Writes the dictionary of each language that has hyphenation patterns in a
// file of its own and a constant that names it, so an app holds the
// dictionaries of the constants it uses and no others.

use std::{
    error::Error,
    fmt::Write,
    fs,
    path::{Path, PathBuf},
};

use hyphenation::{Language, Load, Standard};

const LANGUAGES: [Language; 80] = [
    Language::Afrikaans,
    Language::Albanian,
    Language::Armenian,
    Language::Assamese,
    Language::Basque,
    Language::Belarusian,
    Language::Bengali,
    Language::Bulgarian,
    Language::Catalan,
    Language::Chinese,
    Language::Coptic,
    Language::Croatian,
    Language::Czech,
    Language::Danish,
    Language::Dutch,
    Language::EnglishGB,
    Language::EnglishUS,
    Language::Esperanto,
    Language::Estonian,
    Language::Ethiopic,
    Language::Finnish,
    Language::FinnishScholastic,
    Language::French,
    Language::Friulan,
    Language::Galician,
    Language::Georgian,
    Language::German1901,
    Language::German1996,
    Language::GermanSwiss,
    Language::GreekAncient,
    Language::GreekMono,
    Language::GreekPoly,
    Language::Gujarati,
    Language::Hindi,
    Language::Hungarian,
    Language::Icelandic,
    Language::Indonesian,
    Language::Interlingua,
    Language::Irish,
    Language::Italian,
    Language::Kannada,
    Language::Kurmanji,
    Language::Latin,
    Language::LatinClassic,
    Language::LatinLiturgical,
    Language::Latvian,
    Language::Lithuanian,
    Language::Macedonian,
    Language::Malayalam,
    Language::Marathi,
    Language::Mongolian,
    Language::NorwegianBokmal,
    Language::NorwegianNynorsk,
    Language::Occitan,
    Language::Oriya,
    Language::Pali,
    Language::Panjabi,
    Language::Piedmontese,
    Language::Polish,
    Language::Portuguese,
    Language::Romanian,
    Language::Romansh,
    Language::Russian,
    Language::Sanskrit,
    Language::SerbianCyrillic,
    Language::SerbocroatianCyrillic,
    Language::SerbocroatianLatin,
    Language::SlavonicChurch,
    Language::Slovak,
    Language::Slovenian,
    Language::Spanish,
    Language::Swedish,
    Language::Tamil,
    Language::Telugu,
    Language::Thai,
    Language::Turkish,
    Language::Turkmen,
    Language::Ukrainian,
    Language::Uppersorbian,
    Language::Welsh,
];

pub(crate) fn write() -> Result<(), Box<dyn Error>> {
    let output = PathBuf::from(std::env::var_os("OUT_DIR").ok_or("Cargo did not set OUT_DIR")?);
    let mut constants = String::new();
    let mut names = Vec::with_capacity(LANGUAGES.len());
    for language in LANGUAGES {
        let name = constant_name(&language.to_string());
        write_language(language, &name, &output, &mut constants)?;
        names.push(name);
    }
    let all = names.join(", ");
    writeln!(
        constants,
        "/// The patterns of every language that has some.\n\
         pub const ALL: &[HyphenationDictionary] = &[{all}];"
    )?;
    fs::write(output.join("hyphenation_dictionaries.rs"), constants)?;
    Ok(())
}

fn write_language(
    language: Language,
    name: &str,
    output: &Path,
    constants: &mut String,
) -> Result<(), Box<dyn Error>> {
    let code = language.code();
    let file = format!("{code}.hyphenation");
    let dictionary = Standard::from_embedded(language)?;
    fs::write(output.join(&file), bincode::serialize(&dictionary)?)?;
    writeln!(
        constants,
        "/// The patterns of the language `{code}`.\n\
         pub const {name}: HyphenationDictionary = HyphenationDictionary {{\n\
             language: Language::{language},\n\
             patterns: include_bytes!(concat!(env!(\"OUT_DIR\"), \"/{file}\")),\n\
         }};"
    )?;
    Ok(())
}

// `German1996` as `GERMAN_1996`.
fn constant_name(language: &str) -> String {
    let mut name = String::with_capacity(language.len() + 1);
    let mut after_small = false;
    for ch in language.chars() {
        if after_small && !ch.is_lowercase() {
            name.push('_');
        }
        after_small = ch.is_lowercase();
        name.push(ch.to_ascii_uppercase());
    }
    name
}
