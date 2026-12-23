// The directives the transform puts into naga's IR. naga's GLSL writer writes
// none, so each stands as a call of an empty function named by its number.

use std::collections::BTreeMap;

use naga::{Arena, Block, Function, Handle, Statement};

/// What a directive's marker function is named, around its index.
pub(crate) const MARKER: (&str, &str) = ("cranposepp", "x");

/// What a directive's text starts with when it puts the function it opens
/// under the condition after it.
pub(crate) const FUNCTION_GUARD: &str = "#function ";

pub(crate) fn is_marker(name: &str) -> bool {
    name.starts_with(MARKER.0) && name.ends_with(MARKER.1)
}

/// An empty function a directive's place in the text is a call of.
pub(crate) fn marker(index: usize) -> Function {
    Function {
        name: Some(format!("{}{index}{}", MARKER.0, MARKER.1)),
        arguments: Vec::new(),
        result: None,
        local_variables: Arena::new(),
        expressions: Arena::new(),
        named_expressions: Default::default(),
        body: Block::from_vec(vec![Statement::Return { value: None }]),
        diagnostic_filter_leaf: None,
    }
}

/// Where the transform puts its directives: into a list of their texts, or
/// as calls of their markers.
pub(crate) enum Directives<'a> {
    Collect(Vec<String>),
    Apply(&'a BTreeMap<String, Handle<Function>>),
}

impl Directives<'_> {
    pub(crate) fn directive(&mut self, text: String) -> Statement {
        match self {
            Self::Collect(texts) => {
                if !texts.contains(&text) {
                    texts.push(text);
                }
                Statement::Kill
            }
            Self::Apply(markers) => match markers.get(&text) {
                Some(function) => Statement::Call {
                    function: *function,
                    arguments: Vec::new(),
                    result: None,
                },
                None => Statement::Kill,
            },
        }
    }
}
