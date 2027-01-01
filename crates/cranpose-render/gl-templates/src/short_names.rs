use std::collections::{BTreeMap, BTreeSet};

use naga::{back::glsl::RESERVED_KEYWORDS, keywords::wgsl};

use crate::{
    Template,
    line::{Word, words},
    parts::{Language, Part, function_name, parts},
};

/// Short names for what the shaders of a page declare.
///
/// More than half of a shader's text is names, and a page carries them all. A
/// name that every function reads has one short name in all texts. The
/// parameters and variables of a function count from `a` in each function, so
/// functions that are alike look alike to the compression of a download.
/// The default holds no names, so each text keeps its own.
#[derive(Clone, Debug, Default)]
pub struct ShortNames(Option<Scheme>);

#[derive(Clone, Debug)]
struct Scheme {
    language: Language,
    // The names that a function takes from the text round it.
    page: BTreeSet<String>,
    short: BTreeMap<String, String>,
    // The lines of `ShortNames::table` for the names in functions.
    in_functions: BTreeSet<String>,
}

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
        Self::of(Language::Glsl, texts, [])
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
        Self::of(Language::Wgsl, texts, kept)
    }

    fn of<'t>(
        language: Language,
        texts: impl IntoIterator<Item = &'t str>,
        kept: impl IntoIterator<Item = &'t str>,
    ) -> Self {
        let mut names = Names::default();
        let functions: Vec<&str> = texts
            .into_iter()
            .flat_map(|text| parts(text, language))
            .filter_map(|part| match part {
                Part::Page(text) => {
                    names.read_page(text, language);
                    None
                }
                Part::Function(function) => {
                    names.read_name(function, language);
                    Some(function)
                }
            })
            .collect();
        for text in kept {
            names.keep(text, language);
        }
        let mut scheme = Scheme {
            language,
            page: names.page.iter().map(|name| (*name).to_owned()).collect(),
            short: BTreeMap::new(),
            in_functions: BTreeSet::new(),
        };
        for function in &functions {
            let variables = scheme.variables(function);
            names.count(
                words(function).filter(|word| is_member(word) || !variables.contains(word.text)),
            );
        }
        scheme.short = names.shorten(language);
        for function in functions {
            let (name, _) = function_name(function, language).unwrap_or_default();
            let locals = scheme.locals(function);
            let lines = locals.iter();
            let lines = lines.map(|(long, short)| format!("{short} {long} {name}\n"));
            scheme.in_functions.extend(lines);
        }
        Self(Some(scheme))
    }

    /// `text` with its short names.
    pub fn shorten(&self, text: &str) -> String {
        let Some(scheme) = &self.0 else {
            return text.to_owned();
        };
        let mut short = String::with_capacity(text.len());
        for part in parts(text, scheme.language) {
            let locals = match part {
                Part::Page(_) => BTreeMap::new(),
                Part::Function(function) => scheme.locals(function),
            };
            scheme.write(part.text(), &locals, &mut short);
        }
        short
    }

    // The name by which others find `resource` in `text`, a text with these
    // short names, or `None` where the text does not name it.
    pub(crate) fn found(&self, resource: &str, text: &str) -> Option<String> {
        let short = self.shorten(resource);
        words(text).any(|word| word.text == short).then_some(short)
    }

    /// A line `short name` for each name outside the functions and a line
    /// `short name function` for each one of a function, by which a person
    /// reads the error of a browser.
    pub fn table(&self) -> String {
        let Some(scheme) = &self.0 else {
            return String::new();
        };
        let mut lines: Vec<String> = scheme
            .short
            .iter()
            .map(|(name, short)| format!("{short} {name}\n"))
            .collect();
        lines.sort();
        lines.extend(scheme.in_functions.iter().cloned());
        lines.concat()
    }
}

impl Scheme {
    // The parameters and variables of `function`. A name that the text round it
    // declares too stays out: a function may read both.
    fn variables<'t>(&self, function: &'t str) -> BTreeSet<&'t str> {
        let mut variables: BTreeSet<&str> = match self.language {
            Language::Glsl => function.lines().flat_map(glsl_declarations).collect(),
            Language::Wgsl => wgsl_variables(function).collect(),
        };
        variables.retain(|name| !self.page.contains(*name) && !self.language.reserves(name));
        for word in words(function).filter(|word| word.after.starts_with('(')) {
            variables.remove(word.text);
        }
        variables
    }

    // The short names of the variables of `function`, in the order in which it
    // names them. None is a word that the function takes from elsewhere.
    fn locals<'t>(&self, function: &'t str) -> BTreeMap<&'t str, String> {
        let variables = self.variables(function);
        let named = || words(function).filter(|word| !is_member(word));
        let elsewhere: BTreeSet<&str> = named()
            .filter(|word| !variables.contains(word.text))
            .map(|word| self.short.get(word.text).map_or(word.text, String::as_str))
            .collect();
        let mut free = letters()
            .filter(|short| !elsewhere.contains(short.as_str()) && !self.language.reserves(short));
        let mut locals = BTreeMap::new();
        for word in named().filter(|word| variables.contains(word.text)) {
            locals
                .entry(word.text)
                .or_insert_with(|| free.next().unwrap_or_else(|| word.text.to_owned()));
        }
        locals
    }

    fn write(&self, text: &str, locals: &BTreeMap<&str, String>, short: &mut String) {
        let mut rest = text;
        // Whether the words of the language follow that an attribute takes.
        let mut takes = false;
        for word in words(text) {
            let attribute = word.between.ends_with('@');
            takes &= !word.between.contains(')');
            let local = locals.get(word.text).filter(|_| !is_member(&word));
            let name = local
                .or_else(|| self.short.get(word.text))
                .filter(|_| !attribute && !takes);
            takes |= attribute && matches!(word.text, "builtin" | "interpolate");
            short.push_str(word.between);
            short.push_str(name.map_or(word.text, String::as_str));
            rest = word.after;
        }
        short.push_str(rest);
    }
}

impl Language {
    fn reserves(self, word: &str) -> bool {
        match self {
            Self::Glsl => RESERVED_KEYWORDS.contains(&word),
            Self::Wgsl => {
                wgsl::RESERVED.contains(&word) || wgsl::BUILTIN_IDENTIFIERS.contains(&word)
            }
        }
    }
}

// The words of some texts, and the names among them that get short ones.
#[derive(Default)]
struct Names<'t> {
    // The words that get no name of their function.
    uses: BTreeMap<&'t str, usize>,
    // The functions, the types, the members and the variables outside of
    // functions.
    declared: BTreeSet<&'t str>,
    // Those of them that a function names without what holds them.
    page: BTreeSet<&'t str>,
    // The words that keep their form.
    kept: BTreeSet<&'t str>,
}

impl<'t> Names<'t> {
    fn count(&mut self, words: impl Iterator<Item = Word<'t>>) {
        for word in words {
            *self.uses.entry(word.text).or_default() += 1;
        }
    }

    fn read_name(&mut self, function: &'t str, language: Language) {
        if let Some((name, entry_point)) = function_name(function, language) {
            let owner = if entry_point {
                Owner::Pipeline
            } else {
                Owner::Module
            };
            self.declare(name, &owner);
        }
    }

    fn read_page(&mut self, text: &'t str, language: Language) {
        self.count(words(text));
        match language {
            Language::Glsl => {
                for (name, owner) in text.lines().flat_map(glsl_page_declarations) {
                    self.declare(name, &owner);
                }
            }
            Language::Wgsl => {
                for (name, owner) in wgsl_declarations(text) {
                    self.declare(name, &owner);
                }
            }
        }
    }

    fn declare(&mut self, name: &'t str, owner: &Owner) {
        if !matches!(owner, Owner::Type) {
            self.page.insert(name);
        }
        match owner {
            Owner::Pipeline => self.kept.insert(name),
            Owner::Module | Owner::Type => self.declared.insert(name),
        };
    }

    // Keeps the words of `text`, which others look up.
    fn keep(&mut self, text: &'t str, language: Language) {
        self.count(words(text));
        self.kept.extend(words(text).map(|word| word.text));
        for part in parts(text, language) {
            match part {
                Part::Page(text) => self.page.extend(words(text).map(|word| word.text)),
                Part::Function(function) => {
                    let name = function_name(function, language);
                    self.page.extend(name.map(|(name, _)| name));
                }
            }
        }
    }

    // The names that take the most bytes come first. No short name is a word
    // that others use, so each reads as the long one did.
    fn shorten(&self, language: Language) -> BTreeMap<String, String> {
        let uses = |name: &str| self.uses.get(name).copied().unwrap_or_default();
        let mut longest: Vec<(&str, usize)> = self
            .declared
            .difference(&self.kept)
            .filter(|name| name.len() > 2 && !language.reserves(name) && !names_components(name))
            .map(|name| (*name, uses(name) * (name.len() - 1)))
            .collect();
        longest.sort_by_key(|&(name, bytes)| (std::cmp::Reverse(bytes), name));
        let free = letters().filter(|short| uses(short) == 0 && !language.reserves(short));
        longest
            .into_iter()
            .map(|(name, _)| name.to_string())
            .zip(free)
            .collect()
    }
}

// Whether `word` names a member of what stands ahead of it.
fn is_member(word: &Word<'_>) -> bool {
    word.between.ends_with('.')
}

// Who holds a name that a text declares outside of its functions.
enum Owner {
    // The code of its module alone.
    Module,
    // A type, whose member it names.
    Type,
    // Who makes a pipeline too: a constant of the pipeline, an entry point, or
    // a value that one stage hands the next.
    Pipeline,
}

// The names that a line outside of the functions declares.
fn glsl_page_declarations(line: &str) -> impl Iterator<Item = (&str, Owner)> {
    // The writer indents the members of a type.
    let member = line.starts_with(' ');
    glsl_declarations(line).map(move |name| {
        let fixed = ["gl_", "CP_", "_vs2fs_"];
        let owner = if fixed.iter().any(|prefix| name.starts_with(prefix)) {
            Owner::Pipeline
        } else if member {
            Owner::Type
        } else {
            Owner::Module
        };
        (name, owner)
    })
}

// The names that a line of the GLSL writer's text declares. Each follows its
// type, `struct` or `uniform`, or the brace that closes a block's members.
fn glsl_declarations(line: &str) -> impl Iterator<Item = &str> {
    let directive = line.trim_start().starts_with('#');
    let mut before = "";
    words(line).filter_map(move |word| {
        let types = !matches!(before, "" | "return" | "case" | "else")
            && !before.starts_with(|at: char| at.is_ascii_digit());
        let declares = !directive
            && word.between.ends_with(' ')
            && match word.between.trim() {
                "" => types,
                "}" => true,
                other => other.ends_with(']'),
            };
        before = word.text;
        declares.then_some(word.text)
    })
}

// The names that a WGSL text declares outside of its functions. A word before a
// colon that follows no `var<...>` names a member.
fn wgsl_declarations(text: &str) -> impl Iterator<Item = (&str, Owner)> {
    let mut before = "";
    words(text).filter_map(move |word| {
        let owner = match before {
            "override" => Some(Owner::Pipeline),
            "var" | "const" | "struct" | "alias" => Some(Owner::Module),
            _ if !word.after.trim_start().starts_with(':') => None,
            _ if word.between.trim_end().ends_with('>') => Some(Owner::Module),
            _ => Some(Owner::Type),
        };
        before = word.text;
        owner.map(|owner| (word.text, owner))
    })
}

// The parameters and variables of a WGSL function.
fn wgsl_variables(function: &str) -> impl Iterator<Item = &str> {
    let mut before = "";
    let mut parameters = true;
    words(function).filter_map(move |word| {
        parameters &= !word.between.contains('{');
        let declares = matches!(before, "let" | "var" | "const")
            || parameters && word.after.trim_start().starts_with(':');
        before = word.text;
        declares.then_some(word.text)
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
