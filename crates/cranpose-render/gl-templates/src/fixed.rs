// Moves the value that a pipeline constant can replace into the operator that
// replaces it.
//
// `select(level(), 0.0, OFF)` reaches the text as a call on a line of its own
// and `OFF ? 0.0 : level` after it. A browser takes the side that the constant
// picks and drops the other, so the call goes with that side once it stands
// there. It stays a line of its own in an operator that only the run decides:
// a driver compiles the call in such a side to other code.

use std::collections::{BTreeMap, BTreeSet};

use crate::{
    function::{functions, locals, writers, writes},
    line::Line,
    simplify::ident_offsets,
};

// The writer's text `glsl` with each such call in its operator.
pub(crate) fn run(glsl: &str) -> String {
    let mut lines: Vec<String> = glsl.lines().map(str::to_string).collect();
    let mut moved: Vec<usize> = Vec::new();
    {
        let source: Vec<&str> = glsl.lines().collect();
        let functions = functions(&source);
        let writers = writers(&source, &functions);
        for function in &functions {
            let body = function.start + 1..function.end;
            let locals = locals(&source[body.clone()]);
            for index in body.clone() {
                let Some((name, value)) = settled(source[index], &locals, &writers) else {
                    continue;
                };
                let after = index + 1;
                if let Some(reader) = only_reader(&lines[after..body.end], name)
                    && !source[after..after + reader]
                        .iter()
                        .any(|line| writes(line, &locals, &writers))
                    && let Some(line) = with_side(&lines[after + reader], name, value)
                {
                    lines[after + reader] = line;
                    moved.push(index);
                }
            }
        }
    }
    let mut out = String::with_capacity(glsl.len());
    let mut moved = moved.into_iter().peekable();
    for (index, line) in lines.iter().enumerate() {
        if moved.next_if_eq(&index).is_none() {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

// The local that `line` declares and its value, where the value reads neither
// a local nor what a call changes.
fn settled<'t>(
    line: &'t str,
    locals: &BTreeSet<&str>,
    writers: &BTreeMap<&str, bool>,
) -> Option<(&'t str, &'t str)> {
    let line = Line::of(line);
    let name = line.declared()?;
    let (_, value) = line.text.strip_suffix(';')?.split_once(" = ")?;
    let settled = Line::of(value)
        .names()
        .all(|name| !locals.contains(name) && writers.get(name) != Some(&true));
    settled.then_some((name, value))
}

// The index of the one line that names `name`, where it stands in the block
// that `lines` start in.
fn only_reader(lines: &[String], name: &str) -> Option<usize> {
    let mut readers = lines
        .iter()
        .enumerate()
        .flat_map(|(index, line)| ident_offsets(line, name).into_iter().map(move |_| index));
    let reader = readers.next()?;
    if readers.next().is_some() {
        return None;
    }
    let mut depth = 0_usize;
    for line in lines[..=reader].iter().map(|line| Line::of(line)) {
        if line.text.starts_with('}') {
            depth = depth.checked_sub(1)?;
        }
        if line.text.ends_with('{') {
            depth += 1;
        }
    }
    let opens = Line::of(&lines[reader]).text.ends_with('{');
    (depth == usize::from(opens) && !lines[reader].trim_start().starts_with('}')).then_some(reader)
}

// `line` with `value` in place of `name`, where that is all of a side that a
// constant picks.
fn with_side(line: &str, name: &str, value: &str) -> Option<String> {
    let at = *ident_offsets(line, name).first()?;
    let (before, after) = (line.get(..at)?, line.get(at + name.len()..)?);
    let condition = if after.starts_with(" : ") {
        let head = before.strip_suffix(" ? ")?;
        head.get(operator_start(head)?..)?
    } else if after.starts_with(')') {
        let head = before.strip_suffix(" : ")?;
        let operator = head.get(operator_start(head)?..)?;
        operator.get(..first_side(operator)?)?
    } else {
        return None;
    };
    let constant = Line::of(condition)
        .names()
        .all(|name| matches!(name, "bool" | "int" | "uint" | "float"));
    constant.then(|| format!("{before}{value}{after}"))
}

// Where the operator starts that `head` is the first part of: after the last
// bracket that it leaves open.
fn operator_start(head: &str) -> Option<usize> {
    let mut depth = 0_usize;
    for (at, byte) in head.bytes().enumerate().rev() {
        match byte {
            b')' => depth += 1,
            b'(' if depth == 0 => return Some(at + 1),
            b'(' => depth -= 1,
            _ => {}
        }
    }
    None
}

// Where the condition of `operator` ends.
fn first_side(operator: &str) -> Option<usize> {
    let mut depth = 0_usize;
    for (at, byte) in operator.bytes().enumerate() {
        match byte {
            b'(' => depth += 1,
            b')' => depth = depth.checked_sub(1)?,
            b'?' if depth == 0 => return at.checked_sub(1),
            _ => {}
        }
    }
    None
}
