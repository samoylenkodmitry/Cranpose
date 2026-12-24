use std::collections::{BTreeMap, BTreeSet};

use naga::{back::glsl::RESERVED_KEYWORDS, keywords::wgsl};

use crate::{Template, line::words};

/// A name of a letter or two for each name that the shaders of a page declare.
///
/// More than half of a shader's text is names, and a page carries them all.
/// The default holds no names, so each text keeps its own.
#[derive(Clone, Debug, Default)]
pub struct ShortNames(BTreeMap<String, String>);

impl ShortNames {
    /// The short names of the GLSL of `modules`. A name that two templates
    /// declare has one short name in both, so they still share the code that is
    /// alike.
    ///
    /// What others look up keeps its name: a word that naga's writer reserves,
    /// which its uniform for the first instance is too, a macro of a pipeline
    /// constant, and a value that one stage hands the next.
    pub fn of_glsl(modules: &[(&str, Vec<Template>)]) -> Self {
        let texts = modules
            .iter()
            .flat_map(|(_, templates)| templates)
            .map(|template| template.generated.glsl.as_str());
        let mut names = Names::default();
        for line in texts.flat_map(str::lines) {
            names.count(line);
            names.declared.extend(glsl_declarations(line));
        }
        names.declared.retain(|name| {
            !["gl_", "CP_", "_vs2fs_"]
                .iter()
                .any(|prefix| name.starts_with(prefix))
        });
        names.shorten(|word| RESERVED_KEYWORDS.contains(&word))
    }

    /// The short names of the WGSL `texts`.
    ///
    /// An entry point and a pipeline constant keep their names. So does each
    /// word of `kept`: the texts that join these ones in a module, and the code
    /// that others look for in them.
    pub fn of_wgsl<'t>(
        texts: impl IntoIterator<Item = &'t str>,
        kept: impl IntoIterator<Item = &'t str>,
    ) -> Self {
        let mut names = Names::default();
        let mut others = BTreeSet::new();
        for text in texts {
            names.count(text);
            for (word, reader) in wgsl_declarations(text) {
                match reader {
                    Reader::Module => names.declared.insert(word),
                    Reader::Pipeline => others.insert(word),
                };
            }
        }
        for text in kept {
            names.count(text);
            others.extend(words(text).map(|(_, word)| word));
        }
        names.declared.retain(|name| !others.contains(name));
        names.shorten(|word| {
            wgsl::RESERVED.contains(&word) || wgsl::BUILTIN_IDENTIFIERS.contains(&word)
        })
    }

    /// `text` with its short names.
    pub fn shorten(&self, text: &str) -> String {
        let mut short = String::with_capacity(text.len());
        let mut end = 0;
        // Where the words of the language end that an attribute takes.
        let mut attribute = 0;
        for (start, word) in words(text) {
            short.push_str(&text[end..start]);
            end = start + word.len();
            if text[..start].ends_with('@') {
                let takes = matches!(word, "builtin" | "interpolate");
                let length = takes.then(|| text[end..].find(')')).flatten();
                attribute = end + length.unwrap_or(0);
            }
            let name = self.0.get(word).filter(|_| start >= attribute);
            short.push_str(name.map_or(word, String::as_str));
        }
        short.push_str(&text[end..]);
        short
    }

    // The name by which others find `resource` in `text`, a text with these
    // short names, or `None` where the text does not name it.
    pub(crate) fn found(&self, resource: &str, text: &str) -> Option<String> {
        let short = self.shorten(resource);
        words(text).any(|(_, word)| word == short).then_some(short)
    }

    /// A line `short name` for each name, by which a person reads the error
    /// of a browser.
    pub fn table(&self) -> String {
        let mut lines: Vec<String> = self
            .0
            .iter()
            .map(|(name, short)| format!("{short} {name}\n"))
            .collect();
        lines.sort();
        lines.concat()
    }
}

// The words of some texts, and the names among them that get short ones.
#[derive(Default)]
struct Names<'t> {
    uses: BTreeMap<&'t str, usize>,
    declared: BTreeSet<&'t str>,
}

impl<'t> Names<'t> {
    fn count(&mut self, text: &'t str) {
        for (_, word) in words(text) {
            *self.uses.entry(word).or_default() += 1;
        }
    }

    // The names that take the most bytes come first. No short name is a word
    // of the texts, so each reads as the long one did.
    fn shorten(self, is_reserved: impl Fn(&str) -> bool) -> ShortNames {
        let mut longest: Vec<(&str, usize)> = self
            .declared
            .into_iter()
            .filter(|name| name.len() > 2 && !is_reserved(name) && !names_components(name))
            .map(|name| (name, self.uses[name] * (name.len() - 1)))
            .collect();
        longest.sort_by_key(|&(name, bytes)| (std::cmp::Reverse(bytes), name));
        let free = letters()
            .filter(|short| !self.uses.contains_key(short.as_str()) && !is_reserved(short));
        ShortNames(
            longest
                .into_iter()
                .map(|(name, _)| name.to_string())
                .zip(free)
                .collect(),
        )
    }
}

// The names that a line of the GLSL writer's text declares. Each follows its
// type, `struct` or `uniform`, or the brace that closes a block's members.
fn glsl_declarations(line: &str) -> impl Iterator<Item = &str> {
    let directive = line.trim_start().starts_with('#');
    let mut before = "";
    let mut end = 0;
    words(line).filter_map(move |(start, word)| {
        let between = &line[end..start];
        let types = !matches!(before, "" | "return" | "case" | "else")
            && !before.starts_with(|at: char| at.is_ascii_digit());
        let declares = !directive
            && between.ends_with(' ')
            && match between.trim() {
                "" => types,
                "}" => true,
                other => other.ends_with(']'),
            };
        before = word;
        end = start + word.len();
        declares.then_some(word)
    })
}

// Who takes a name that a WGSL text declares.
enum Reader {
    // The code of its module alone.
    Module,
    // Who makes a pipeline too: an entry point, or a constant of the pipeline.
    Pipeline,
}

// The names that a WGSL text declares. A word before a colon names a member, a
// parameter or a variable.
fn wgsl_declarations(text: &str) -> impl Iterator<Item = (&str, Reader)> {
    let mut before = "";
    let mut entry_point = false;
    words(text).filter_map(move |(start, word)| {
        let stage = matches!(word, "vertex" | "fragment" | "compute");
        entry_point |= stage && text[..start].ends_with('@');
        let after = &text[start + word.len()..];
        let reader = match before {
            "override" => Some(Reader::Pipeline),
            "fn" if std::mem::take(&mut entry_point) => Some(Reader::Pipeline),
            "fn" | "let" | "var" | "const" | "struct" | "alias" => Some(Reader::Module),
            _ => after
                .trim_start()
                .starts_with(':')
                .then_some(Reader::Module),
        };
        before = word;
        reader.map(|reader| (word, reader))
    })
}

// Whether a vector takes `name` for its components.
fn names_components(name: &str) -> bool {
    name.len() <= 4
        && ["xyzw", "rgba", "stpq"]
            .into_iter()
            .any(|of| name.chars().all(|at| of.contains(at)))
}

// `a` to `Z`, then two letters or a letter and a digit.
fn letters() -> impl Iterator<Item = String> {
    let letters = || ('a'..='z').chain('A'..='Z');
    letters()
        .map(String::from)
        .chain(letters().flat_map(move |first| {
            letters()
                .chain('0'..='9')
                .map(move |second| String::from_iter([first, second]))
        }))
}
