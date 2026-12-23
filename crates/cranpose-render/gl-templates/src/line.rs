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
        let text = self.text;
        let word = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_';
        let mut at = 0;
        std::iter::from_fn(move || {
            let bytes = text.as_bytes();
            loop {
                while at < bytes.len() && !word(bytes[at]) {
                    at += 1;
                }
                let start = at;
                while at < bytes.len() && word(bytes[at]) {
                    at += 1;
                }
                if start == at {
                    return None;
                }
                let member = start > 0 && bytes[start - 1] == b'.';
                if !member && !bytes[start].is_ascii_digit() {
                    return text.get(start..at);
                }
            }
        })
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
