// Writes the read of a uniform at a constant place where it stands.
//
// A shader reads its uniforms through functions such as `get_float(142u)`,
// which find the vector and the component of a slot. A browser guards both
// against a wrong index in each copy of the function, and a driver compiles
// each copy before it folds the index. `uniforms[35].z` has neither.

use std::collections::BTreeMap;

use crate::{
    function::{Function, functions, written_globals},
    line::Line,
    simplify::ident_offsets,
};

// A read of more vectors stays a call, which is the shorter text.
const MAX_VECTORS: usize = 2;

// The writer's text `glsl` with each such read in place of its call.
pub(crate) fn run(glsl: &str) -> String {
    let lines: Vec<&str> = glsl.lines().collect();
    let functions = functions(&lines);
    let readers = Readers::of(&lines, &functions);
    let mut out = String::with_capacity(glsl.len());
    for (at, line) in lines.iter().enumerate() {
        // The line that names a function is no call of it.
        if functions.iter().any(|function| function.start == at) {
            out.push_str(line);
        } else {
            out.push_str(&readers.written_out(line));
        }
        out.push('\n');
    }
    out
}

// The functions that return components of an array of vectors that nothing
// writes, each with its parameters and the text of that value, and the
// lengths of such arrays.
struct Readers<'t> {
    values: BTreeMap<&'t str, (Vec<&'t str>, String)>,
    lengths: BTreeMap<&'t str, u32>,
}

// One component of one vector of an array: `array[vector][component]`.
struct Slot<'t> {
    array: &'t str,
    vector: &'t str,
    component: &'t str,
}

impl<'t> Readers<'t> {
    // The writer declares a function ahead of its callers.
    fn of(lines: &[&'t str], functions: &[Function<'t>]) -> Self {
        let written = written_globals(lines, functions);
        let arrays = lines.iter().filter_map(|line| vector_array(line));
        let mut readers = Self {
            values: BTreeMap::new(),
            lengths: arrays.filter(|(name, _)| !written.contains(name)).collect(),
        };
        for function in functions {
            let parameters = lines[function.start]
                .split_once('(')
                .and_then(|(_, rest)| rest.strip_suffix(") {"))
                .map(|list| {
                    list.split(", ")
                        .filter_map(|item| Some(item.split_once(' ')?.1))
                });
            let value = returned(&lines[function.start + 1..function.end])
                .map(|value| readers.with_calls(&value, Some));
            if let (Some(parameters), Some(value)) = (parameters, value)
                && slots(&value).is_some_and(|slots| {
                    slots
                        .iter()
                        .all(|slot| readers.length(slot.array).is_some())
                })
            {
                readers
                    .values
                    .insert(function.name, (parameters.collect(), value));
            }
        }
        readers
    }

    // `line` with the calls that read a constant place written out.
    fn written_out(&self, line: &str) -> String {
        self.with_calls(line, |value| self.read(&slots(&value)?))
    }

    // `text` with what `replacement` gives for the value of each call.
    fn with_calls(&self, text: &str, replacement: impl Fn(String) -> Option<String>) -> String {
        let mut text = text.to_string();
        for (name, (parameters, value)) in &self.values {
            for start in ident_offsets(&text, name).into_iter().rev() {
                let open = start + name.len();
                let call = closing(&text, open)
                    .and_then(|end| Some((end, text.get(open + 1..end)?.split(", "))));
                let Some((end, arguments)) = call else {
                    continue;
                };
                let given = parameters
                    .iter()
                    .zip(arguments)
                    .fold(value.clone(), |value, (parameter, argument)| {
                        with_ident(&value, parameter, argument)
                    });
                if let Some(new) = replacement(given) {
                    text.replace_range(start..=end, &new);
                }
            }
        }
        text
    }

    // The text that reads `slots`, the neighbours in one vector together: none
    // for an index that the run decides and for a place outside its array.
    fn read(&self, slots: &[Slot<'_>]) -> Option<String> {
        let mut vectors: Vec<(&str, u32, String)> = Vec::new();
        for slot in slots {
            let vector = constant(slot.vector).filter(|at| Some(*at) < self.length(slot.array))?;
            let component = usize::try_from(constant(slot.component)?).ok()?;
            let component = char::from(*b"xyzw".get(component)?);
            match vectors.last_mut() {
                Some((array, last, components)) if (*array, *last) == (slot.array, vector) => {
                    components.push(component);
                }
                _ => vectors.push((slot.array, vector, component.to_string())),
            }
        }
        let vectors: Vec<String> = vectors
            .iter()
            .map(|(array, vector, components)| match components.as_str() {
                "xyzw" => format!("{array}[{vector}]"),
                some => format!("{array}[{vector}].{some}"),
            })
            .collect();
        Some(match vectors.as_slice() {
            [one] => one.clone(),
            several if several.len() > MAX_VECTORS => return None,
            several => format!("vec{}({})", slots.len(), several.join(", ")),
        })
    }

    // The length of `array`, `slots` or a member of a uniform as `block.slots`.
    fn length(&self, array: &str) -> Option<u32> {
        self.lengths.get(array.rsplit('.').next()?).copied()
    }
}

// The name and the length of the array of vectors that `line` declares.
fn vector_array(line: &str) -> Option<(&str, u32)> {
    let (_, declared) = line.split_once("vec4 ")?;
    let (name, rest) = declared.split_once('[')?;
    let (length, _) = rest.split_once("];")?;
    Some((name, length.parse().ok()?))
}

// What the lines of a function return, its locals written out: none for a
// body that does more than name values and return one.
fn returned(body: &[&str]) -> Option<String> {
    let (last, named) = body.split_last()?;
    let mut value = last
        .trim()
        .strip_prefix("return ")?
        .strip_suffix(';')?
        .to_string();
    for line in named.iter().rev().map(|line| Line::of(line)) {
        let name = line.declared()?;
        let (_, given) = line.text.strip_suffix(';')?.split_once(" = ")?;
        value = with_ident(&value, name, given);
    }
    Some(value)
}

// The slots that `text` reads, one alone or the list of a vector: none for any
// other text.
fn slots(text: &str) -> Option<Vec<Slot<'_>>> {
    let parts = match text.strip_prefix("vec") {
        Some(list) => list.get(1..)?.strip_prefix('(')?.strip_suffix(')')?,
        None => text,
    };
    parts
        .split(", ")
        .map(|part| {
            let open = part.find('[')?;
            let end = closing(part, open)?;
            Some(Slot {
                array: part.get(..open)?,
                vector: part.get(open + 1..end)?,
                component: part.get(end + 1..)?.strip_prefix('[')?.strip_suffix(']')?,
            })
        })
        .collect()
}

fn with_ident(text: &str, ident: &str, replacement: &str) -> String {
    let mut out = text.to_string();
    for at in ident_offsets(text, ident).into_iter().rev() {
        out.replace_range(at..at + ident.len(), replacement);
    }
    out
}

// The bracket that closes the one at `open`.
fn closing(text: &str, open: usize) -> Option<usize> {
    let mut depth = 0_usize;
    for (at, byte) in text.bytes().enumerate().skip(open) {
        match byte {
            b'(' | b'[' => depth += 1,
            b')' | b']' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(at);
                }
            }
            _ if depth == 0 => return None,
            _ => {}
        }
    }
    None
}

// The value of `text`, sums and products of `u32` literals.
fn constant(text: &str) -> Option<u32> {
    let (value, rest) = sum(text)?;
    rest.trim().is_empty().then_some(value)
}

fn sum(text: &str) -> Option<(u32, &str)> {
    let (mut value, mut rest) = product(text)?;
    while let Some((operator, tail)) = operator(rest, "+-") {
        let (right, after) = product(tail)?;
        value = match operator {
            '+' => value.checked_add(right)?,
            _ => value.checked_sub(right)?,
        };
        rest = after;
    }
    Some((value, rest))
}

fn product(text: &str) -> Option<(u32, &str)> {
    let (mut value, mut rest) = factor(text)?;
    while let Some((operator, tail)) = operator(rest, "*/%") {
        let (right, after) = factor(tail)?;
        value = match operator {
            '*' => value.checked_mul(right)?,
            '/' => value.checked_div(right)?,
            _ => value.checked_rem(right)?,
        };
        rest = after;
    }
    Some((value, rest))
}

fn operator<'t>(rest: &'t str, among: &str) -> Option<(char, &'t str)> {
    let rest = rest.trim_start();
    let first = rest.chars().next().filter(|at| among.contains(*at))?;
    Some((first, rest.strip_prefix(first)?))
}

fn factor(text: &str) -> Option<(u32, &str)> {
    let text = text.trim_start();
    if let Some(inner) = text.strip_prefix('(') {
        let (value, rest) = sum(inner)?;
        return Some((value, rest.trim_start().strip_prefix(')')?));
    }
    let end = text.find(|at: char| !at.is_ascii_digit())?;
    let (number, rest) = text.split_at(end);
    Some((number.parse().ok()?, rest.strip_prefix('u')?))
}
