// The functions of the writer's text.

use std::collections::{BTreeMap, BTreeSet};

use crate::line::Line;

// A function's name, the line of its signature and that of its last brace.
pub(crate) struct Function<'t> {
    pub(crate) name: &'t str,
    pub(crate) start: usize,
    pub(crate) end: usize,
}

pub(crate) fn functions<'t>(lines: &[&'t str]) -> Vec<Function<'t>> {
    let mut found = Vec::new();
    let mut open: Option<(&'t str, usize)> = None;
    for (index, line) in lines.iter().enumerate() {
        if *line == "}"
            && let Some((name, start)) = open.take()
        {
            found.push(Function {
                name,
                start,
                end: index,
            });
        } else if let Some(name) = signature(line) {
            open = Some((name, index));
        }
    }
    found
}

// The name of the function that `line` opens.
pub(crate) fn signature(line: &str) -> Option<&str> {
    if line.starts_with([' ', '#']) || !line.ends_with(") {") {
        return None;
    }
    line.split_once('(')?.0.split(' ').next_back()
}

// Each function with whether a call of it does more than return a value: it
// ends the fragment, or writes an argument or a global.
pub(crate) fn writers<'t>(
    lines: &[&'t str],
    functions: &[Function<'t>],
) -> BTreeMap<&'t str, bool> {
    let mut writers = BTreeMap::new();
    for function in functions {
        let signature = lines[function.start];
        let body = &lines[function.start + 1..function.end];
        let locals = locals(body);
        let writes =
            signature.contains("out ") || body.iter().any(|line| writes(line, &locals, &writers));
        writers.insert(function.name, writes);
    }
    writers
}

pub(crate) fn locals<'t>(body: &[&'t str]) -> BTreeSet<&'t str> {
    body.iter()
        .filter_map(|line| Line::of(line).declared())
        .collect()
}

// Whether `line` ends the fragment or writes more than the `locals` of its
// function.
pub(crate) fn writes(line: &str, locals: &BTreeSet<&str>, writers: &BTreeMap<&str, bool>) -> bool {
    let line = Line::of(line);
    line.text == "discard;"
        || line.names().any(|name| writers.get(name) == Some(&true))
        || line.stored().is_some_and(|name| !locals.contains(name))
}

// The variables that some function stores to and that are none of its locals.
pub(crate) fn written_globals<'t>(
    lines: &[&'t str],
    functions: &[Function<'t>],
) -> BTreeSet<&'t str> {
    let mut written = BTreeSet::new();
    for function in functions {
        let body = &lines[function.start + 1..function.end];
        let locals = locals(body);
        let stored = body.iter().filter_map(|line| Line::of(line).stored());
        written.extend(stored.filter(|name| !locals.contains(name)));
    }
    written
}
