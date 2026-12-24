// Puts each value under the condition of the lines that read it.
//
// The constants rule out sides of an `if`, and with them the readers of
// values worked out before it. A driver parses such a value and compiles it
// for every pipeline, and only then finds that nobody reads it.

use std::collections::{BTreeMap, BTreeSet};

use crate::{
    condition::Condition,
    directives::{Directive, marker_index, marker_name},
    function::{functions, locals, writers},
    line::Line,
};

// The most tests in the condition of a value, and in that of a function: one
// with more stays in every pipeline.
const MAX_TESTS: usize = 16;
const MAX_FUNCTION_TESTS: usize = 48;

// How often the lines of a function are walked for what they read. A loop
// takes more than one walk; a function that needs more than these stays as it
// is.
const MAX_WALKS: usize = 8;

// `glsl`, the writer's text with a marker for each of `directives`, with each
// value under the condition of its readers. New directives join the list.
pub(crate) fn run(glsl: &str, directives: &mut Vec<(Directive, usize)>) -> String {
    let lines: Vec<&str> = glsl.lines().collect();
    let functions = functions(&lines);
    let writers = writers(&lines, &functions);
    let mut reach: BTreeMap<&str, Condition> = BTreeMap::new();
    let mut bodies = Vec::with_capacity(functions.len());
    // A function stands after those it calls.
    for function in functions.iter().rev() {
        let called = match function.name {
            "main" => Condition::ALWAYS,
            name => match reach.get(name) {
                Some(called) if called.tests() > MAX_FUNCTION_TESTS => Condition::ALWAYS,
                called => called.cloned().unwrap_or(Condition::NEVER),
            },
        };
        let body = Body::of(
            &lines[function.start + 1..function.end],
            directives,
            &writers,
        );
        let kept = body.kept();
        for (line, condition) in body.lines.iter().zip(&kept) {
            for callee in line.names().filter(|name| writers.contains_key(name)) {
                let here = Condition::all([called.clone(), condition.clone()]);
                let known = reach.entry(callee).or_insert(Condition::NEVER);
                *known = Condition::any([std::mem::replace(known, Condition::NEVER), here]);
            }
        }
        bodies.push((called, body, kept));
    }
    let mut out = Text {
        lines: Vec::with_capacity(lines.len()),
        directives: directives
            .iter()
            .map(|(directive, _)| directive.clone())
            .collect(),
    };
    let mut next = 0;
    for (function, (called, body, kept)) in functions.iter().zip(bodies.into_iter().rev()) {
        for line in &lines[next..function.start] {
            out.lines.push((*line).to_string());
        }
        next = function.end;
        if called.is_never() {
            next += 1;
            continue;
        }
        out.lines.push(lines[function.start].to_string());
        if !called.is_always() {
            out.directive(Directive::Function(called.clone()));
        }
        out.body(&body, &kept, 0..body.lines.len(), &[called]);
    }
    for line in &lines[next..] {
        out.lines.push((*line).to_string());
    }
    *directives = out
        .directives
        .into_iter()
        .map(|directive| (directive, 0))
        .collect();
    for marker in out
        .lines
        .iter()
        .filter_map(|line| marker_index(line.trim()))
    {
        directives[marker].1 += 1;
    }
    let mut text = out.lines.join("\n");
    text.push('\n');
    text
}

// What a line does with the values of its function.
#[derive(Clone, Copy, PartialEq)]
enum Kind<'t> {
    // A directive's marker, a brace that closes, an `else`.
    Mark,
    // `if` or a loop: it stands where something in it does.
    Opens,
    // It gives a local its value and does nothing else.
    Gives(&'t str),
    // It declares a local with a value that reads nothing. Such a line costs a
    // driver less than a condition costs the page, so it goes only when no
    // pipeline reads the local.
    Starts(&'t str),
    Stays,
}

impl<'t> Kind<'t> {
    fn of(line: Line<'t>, locals: &BTreeSet<&str>, writers: &BTreeMap<&str, bool>) -> Self {
        if line.text.starts_with('}') {
            return Self::Mark;
        }
        if line.opens_alone() {
            return Self::Opens;
        }
        let pure = !line.names().any(|name| writers.get(name) == Some(&true));
        match line.stored() {
            Some(name) if line.declares_constant(writers) => Self::Starts(name),
            Some(name) if pure && locals.contains(name) => Self::Gives(name),
            _ => Self::Stays,
        }
    }
}

struct Body<'t> {
    lines: Vec<Line<'t>>,
    kinds: Vec<Kind<'t>>,
    // The condition of the directives around each line.
    paths: Vec<Condition>,
    // The line that opens the block around each line.
    parents: Vec<Option<usize>>,
    // Where the block or the directive that a line opens ends.
    ends: Vec<usize>,
    // The condition that a line's marker opens.
    opened: Vec<Option<Condition>>,
    locals: BTreeSet<&'t str>,
}

impl<'t> Body<'t> {
    fn of(
        lines: &[&'t str],
        directives: &[(Directive, usize)],
        writers: &BTreeMap<&'t str, bool>,
    ) -> Self {
        let locals = locals(lines);
        let count = lines.len();
        let mut body = Self {
            lines: lines.iter().map(|line| Line::of(line)).collect(),
            kinds: Vec::with_capacity(count),
            paths: Vec::with_capacity(count),
            parents: Vec::with_capacity(count),
            ends: (0..count).collect(),
            opened: vec![None; count],
            locals,
        };
        let mut blocks: Vec<usize> = Vec::new();
        let mut around: Vec<(usize, Condition)> = Vec::new();
        for (index, line) in body.lines.iter().copied().enumerate() {
            if line.closes()
                && let Some(open) = blocks.pop()
            {
                body.ends[open] = index;
            }
            let directive = marker_index(line.text).and_then(|marker| directives.get(marker));
            if let Some((Directive::EndIf, _)) = directive
                && let Some((open, _)) = around.pop()
            {
                body.ends[open] = index;
            }
            body.paths
                .push(Condition::all(around.iter().map(|(_, when)| when.clone())));
            body.parents.push(blocks.last().copied());
            body.kinds.push(match directive {
                Some(_) => Kind::Mark,
                None => Kind::of(line, &body.locals, writers),
            });
            if let Some((Directive::If(when), _)) = directive {
                body.opened[index] = Some(when.clone());
                around.push((index, when.clone()));
            }
            if line.opens() {
                blocks.push(index);
            }
        }
        body
    }

    // The condition under which each line stays.
    fn kept(&self) -> Vec<Condition> {
        let mut read: BTreeMap<&str, Condition> = BTreeMap::new();
        for _ in 0..MAX_WALKS {
            let before = read.clone();
            let kept = self.walk(&mut read);
            if read == before {
                return kept;
            }
        }
        self.paths.clone()
    }

    // The condition of each line where the values of `read` are read under
    // theirs. What the lines read joins it.
    fn walk(&self, read: &mut BTreeMap<&'t str, Condition>) -> Vec<Condition> {
        let mut kept = vec![Condition::NEVER; self.lines.len()];
        for index in (0..self.lines.len()).rev() {
            let line = self.lines[index];
            let path = &self.paths[index];
            let given = match self.kinds[index] {
                Kind::Mark => continue,
                Kind::Stays => {
                    kept[index] = path.clone();
                    None
                }
                Kind::Opens => {
                    if kept[index].tests() > MAX_TESTS {
                        kept[index] = path.clone();
                    }
                    None
                }
                Kind::Starts(name) => {
                    if read.get(name).is_some_and(|readers| !readers.is_never()) {
                        kept[index] = path.clone();
                    }
                    Some(name)
                }
                Kind::Gives(name) => {
                    let readers = read.get(name).cloned().unwrap_or(Condition::NEVER);
                    kept[index] = Condition::all([path.clone(), readers]);
                    Some(name)
                }
            };
            if let Some(parent) = self.parents[index]
                && !matches!(self.kinds[index], Kind::Starts(_))
            {
                kept[parent] = Condition::any([kept[parent].clone(), kept[index].clone()]);
            }
            for name in line.names().filter(|name| self.locals.contains(name)) {
                if given == Some(name) {
                    continue;
                }
                let readers = read.entry(name).or_insert(Condition::NEVER);
                let joined = Condition::any([readers.clone(), kept[index].clone()]);
                *readers = if joined.tests() > MAX_TESTS {
                    Condition::ALWAYS
                } else {
                    joined
                };
            }
        }
        kept
    }
}

struct Text {
    lines: Vec<String>,
    directives: Vec<Directive>,
}

impl Text {
    fn directive(&mut self, directive: Directive) {
        let known = self.directives.iter().position(|known| *known == directive);
        let index = known.unwrap_or_else(|| {
            self.directives.push(directive);
            self.directives.len() - 1
        });
        self.lines.push(format!("    {}();", marker_name(index)));
    }

    // Writes the lines `range` of `body` where all of `facts` hold.
    fn body(
        &mut self,
        body: &Body<'_>,
        kept: &[Condition],
        range: std::ops::Range<usize>,
        facts: &[Condition],
    ) {
        // The directive that ends with the text so far.
        let mut last: Option<Condition> = None;
        let mut index = range.start;
        while index < range.end {
            let end = body.ends[index];
            let (when, inner) = match (&body.opened[index], body.kinds[index]) {
                (Some(when), _) => (when, index + 1..end),
                // The function's own directive, written anew.
                (None, Kind::Mark) if !body.lines[index].text.starts_with('}') => {
                    index += 1;
                    continue;
                }
                (None, Kind::Mark) => (&Condition::ALWAYS, index..index + 1),
                (None, _) => (&kept[index], index..end + 1),
            };
            let when = when.given(facts);
            let mark = self.lines.len();
            if when.is_never() {
                index = end + 1;
                continue;
            }
            let joins = last.as_ref() == Some(&when);
            if joins {
                self.lines.pop();
            } else if !when.is_always() {
                self.directive(Directive::If(when.clone()));
            }
            let start = self.lines.len();
            let mut facts = facts.to_vec();
            facts.push(when.clone());
            if body.opened[index].is_some() {
                self.body(body, kept, inner, &facts);
            } else {
                self.lines.push(indented(body.lines[index].text));
                if end > index {
                    self.body(body, kept, index + 1..end, &facts);
                    self.lines.push(indented(body.lines[end].text));
                }
            }
            if when.is_always() {
                last = None;
            } else if self.lines.len() == start && !joins {
                self.lines.truncate(mark);
            } else {
                self.directive(Directive::EndIf);
                last = Some(when);
            }
            index = end + 1;
        }
    }
}

fn indented(line: &str) -> String {
    format!("    {line}")
}
