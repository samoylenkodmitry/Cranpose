// The functions of a shader's text and what lies between them.

use crate::{function::signature, line::words};

#[derive(Clone, Copy, Debug)]
pub(crate) enum Language {
    // The text of naga's writer.
    Glsl,
    Wgsl,
}

// A piece of a text.
#[derive(Clone, Copy)]
pub(crate) enum Part<'t> {
    // What lies between two functions.
    Page(&'t str),
    // A function from the start of its declaration to the brace that closes it.
    Function(&'t str),
}

impl<'t> Part<'t> {
    pub(crate) fn text(self) -> &'t str {
        let (Self::Page(text) | Self::Function(text)) = self;
        text
    }
}

// The parts of `text` in its order. A function that the text does not close is
// no function of it, such as the head of one that others look up.
pub(crate) fn parts(text: &str, language: Language) -> impl Iterator<Item = Part<'_>> {
    let mut rest = text;
    std::iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        let (start, length) = match language {
            Language::Glsl => glsl_function(rest),
            Language::Wgsl => wgsl_function(rest),
        }
        .unwrap_or((rest.len(), 0));
        let (between, function) = rest.split_at(start);
        if !between.is_empty() {
            rest = function;
            return Some(Part::Page(between));
        }
        let (function, after) = function.split_at(length);
        rest = after;
        Some(Part::Function(function))
    })
}

// The name of a function, and whether a pipeline takes it as its entry point.
pub(crate) fn function_name(function: &str, language: Language) -> Option<(&str, bool)> {
    if matches!(language, Language::Glsl) {
        return Some((signature(function.lines().next()?)?, false));
    }
    let mut before = "";
    let mut entry_point = false;
    words(function).find_map(|word| {
        let stage = matches!(word.text, "vertex" | "fragment" | "compute");
        entry_point |= stage && word.between.ends_with('@');
        let named = before == "fn";
        before = word.text;
        named.then_some((word.text, entry_point))
    })
}

// Where the first function starts, and its length.
fn glsl_function(text: &str) -> Option<(usize, usize)> {
    let mut at = 0;
    let mut start = None;
    for line in text.split_inclusive('\n') {
        let shown = line.strip_suffix('\n').unwrap_or(line);
        if start.is_none() && signature(shown).is_some() {
            start = Some(at);
        }
        at += line.len();
        if let Some(start) = start
            && shown == "}"
        {
            return Some((start, at - start));
        }
    }
    None
}

// A function starts with its attributes.
fn wgsl_function(text: &str) -> Option<(usize, usize)> {
    let word = words(text).find(|word| word.text == "fn")?;
    let (before, _) = text.split_at(text.len() - word.after.len() - word.text.len());
    let start = before.rfind([';', '}']).map_or(0, |end| end + 1);
    let mut depth = 0;
    let close = word.after.find(|at| {
        depth += i32::from(at == '{') - i32::from(at == '}');
        at == '}' && depth == 0
    });
    let left = word.after.len() - close? - 1;
    Some((start, text.len() - left - start))
}
