// A line of the writer's text.

use std::collections::BTreeMap;

#[derive(Clone, Copy)]
pub(crate) struct Line<'t> {
    pub(crate) text: &'t str,
}

impl<'t> Line<'t> {
    pub(crate) fn of(line: &'t str) -> Self {
        Self { text: line.trim() }
    }

    pub(crate) fn opens(self) -> bool {
        self.text.ends_with('{') && !self.text.starts_with('}')
    }

    // Whether a block it opens can go once nothing is left in it. The rest of
    // a `switch` would take over what a case leaves.
    pub(crate) fn opens_alone(self) -> bool {
        self.opens()
            && ["if ", "if(", "while", "for"]
                .iter()
                .any(|word| self.text.starts_with(word))
    }

    pub(crate) fn closes(self) -> bool {
        self.text == "}"
    }

    // The names it takes, without members.
    pub(crate) fn names(self) -> impl Iterator<Item = &'t str> {
        words(self.text)
            .filter(|word| {
                !word.between.ends_with('.')
                    && !word.text.starts_with(|at: char| at.is_ascii_digit())
            })
            .map(|word| word.text)
    }

    // The local it declares: `type name = value;` or `type name;`.
    pub(crate) fn declared(self) -> Option<&'t str> {
        let (kind, rest) = self
            .text
            .strip_prefix("const ")
            .unwrap_or(self.text)
            .split_once(' ')?;
        let end = rest.find(|at: char| !at.is_ascii_alphanumeric() && at != '_')?;
        let (name, tail) = rest.split_at(end);
        let declares = !kind.is_empty()
            && kind
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
            && !matches!(kind, "return" | "case" | "else")
            && !name.is_empty()
            && (tail == ";" || tail.starts_with(" = ") || tail.starts_with('['))
            && tail.ends_with(';');
        declares.then_some(name)
    }

    // Whether it declares a local with a value of constants alone.
    pub(crate) fn declares_constant(self, functions: &BTreeMap<&str, bool>) -> bool {
        let Some((_, value)) = self.text.split_once(" = ") else {
            return false;
        };
        self.declared().is_some()
            && Line::of(value).names().all(|name| {
                let made = value.contains(&format!("{name}(")) && !functions.contains_key(name);
                made || matches!(name, "true" | "false")
            })
    }

    // The variable that it stores to, a member or an element of it included.
    pub(crate) fn assigned(self) -> Option<&'t str> {
        let (place, _) = self.text.strip_suffix(';')?.split_once(" = ")?;
        let end = place.find(['.', '[']).unwrap_or(place.len());
        let (name, tail) = place.split_at(end);
        let whole = !name.is_empty()
            && name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
            && (!tail.contains(' ') || tail.ends_with(']'));
        whole.then_some(name)
    }

    pub(crate) fn stored(self) -> Option<&'t str> {
        self.declared().or_else(|| self.assigned())
    }
}

// A name, a keyword or a number of a text, with what lies between the word ahead
// of it and itself, and all that comes after it.
pub(crate) struct Word<'t> {
    pub(crate) between: &'t str,
    pub(crate) text: &'t str,
    pub(crate) after: &'t str,
}

pub(crate) fn words(text: &str) -> impl Iterator<Item = Word<'_>> {
    let is_word = |at: char| at.is_ascii_alphanumeric() || at == '_';
    let mut rest = text;
    std::iter::from_fn(move || {
        let (between, word) = rest.split_at(rest.find(is_word)?);
        let end = word.find(|at| !is_word(at)).unwrap_or(word.len());
        let (text, after) = word.split_at(end);
        rest = after;
        Some(Word {
            between,
            text,
            after,
        })
    })
}
