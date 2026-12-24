// The directives the transform puts into naga's IR. naga's GLSL writer writes
// none, so each stands as a call of an empty function named by its number.

use std::collections::BTreeMap;

use naga::{Arena, Block, Function, Handle, Statement};

use crate::condition::Condition;

/// What a directive's marker function is named, around its index.
pub(crate) const MARKER: (&str, &str) = ("cranposepp", "x");

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Directive {
    If(Condition),
    EndIf,
    // Puts the function it opens under the condition.
    Function(Condition),
}

impl Directive {
    pub(crate) fn condition(&self) -> Option<&Condition> {
        match self {
            Self::If(condition) | Self::Function(condition) => Some(condition),
            Self::EndIf => None,
        }
    }
}

pub(crate) fn is_marker(name: &str) -> bool {
    name.starts_with(MARKER.0) && name.ends_with(MARKER.1)
}

pub(crate) fn marker_name(index: usize) -> String {
    format!("{}{index}{}", MARKER.0, MARKER.1)
}

// The directive that the written `line` stands for.
pub(crate) fn marker_index(line: &str) -> Option<usize> {
    let call = line.strip_prefix(MARKER.0)?.strip_suffix("();")?;
    call.strip_suffix(MARKER.1)?.parse().ok()
}

/// An empty function a directive's place in the text is a call of.
pub(crate) fn marker(index: usize) -> Function {
    Function {
        name: Some(marker_name(index)),
        arguments: Vec::new(),
        result: None,
        local_variables: Arena::new(),
        expressions: Arena::new(),
        named_expressions: Default::default(),
        body: Block::from_vec(vec![Statement::Return { value: None }]),
        diagnostic_filter_leaf: None,
    }
}

/// Where the transform puts its directives: into a list, or as calls of their
/// markers.
pub(crate) enum Directives<'a> {
    // Each directive once, with how often the bodies take it.
    Collect(Vec<(Directive, usize)>),
    Apply(&'a BTreeMap<Directive, Handle<Function>>),
}

impl Directives<'_> {
    // The statement that stands for `directive`.
    pub(crate) fn take(&mut self, directive: Directive) -> Statement {
        match self {
            Self::Collect(directives) => {
                match directives.iter_mut().find(|(known, _)| *known == directive) {
                    Some((_, uses)) => *uses += 1,
                    None => directives.push((directive, 1)),
                }
                Statement::Kill
            }
            Self::Apply(markers) => match markers.get(&directive) {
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
