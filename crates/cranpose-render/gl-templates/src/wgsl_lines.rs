// Puts `//#if` lines into WGSL, in a build script.
//
// A WebGPU browser hands the driver the whole code of a module, with the code
// that a pipeline's constants rule out. The driver compiles that code before
// it drops it. The lines name the constants that leave the code between them
// something to do, by the same evaluation as the directives of the GLSL
// templates. A page takes the other code out of the text for each pipeline.
// The lines at the start hold the value of each constant that a pipeline
// leaves out.
//
// The lines are comments, so the text stays the module it was. An `if` that
// the constants decide loses its condition and the side that they rule out.
// The other side stays as a block, so a function still returns on each way
// through it.

use std::ops::Range;

use naga::{Block, Span, Statement};

use crate::{
    condition::Condition,
    evaluation::{Evaluation, Validated},
    generate::validate,
    partial::Partial,
    template_code::macros,
    transform::{Calls, is_operator, leaves, reachability},
};

/// The `parts` of a WGSL module with `//#if` and `//#endif` lines around the
/// code that the module's pipeline constants can rule out. The text in front
/// of them, `prelude`, stays without lines. No text holds comments.
pub fn wgsl_with_lines(prelude: &str, parts: &[&str]) -> Result<Vec<String>, String> {
    let source = &[&[prelude], parts].concat().concat();
    let module =
        naga::front::wgsl::parse_str(source).map_err(|error| error.emit_to_string(source))?;
    let info = validate(&module)?;
    let shader = Validated {
        module: &module,
        info: &info,
    };
    let mut regions = Vec::new();
    let mut calls: Vec<Calls> = Vec::new();
    for body in shader.bodies() {
        let partials = Evaluation::run(&shader, body, &[]).0;
        let mut pass = Pass {
            source,
            partials: &partials,
            guards: Vec::new(),
            calls: Vec::new(),
            regions: &mut regions,
        };
        pass.block(&body.0.body)?;
        calls.push(pass.calls);
    }
    let reached: Vec<Vec<Condition>> = (0..module.entry_points.len())
        .map(|root| reachability(&module, &calls, root))
        .collect();
    for (handle, function) in module.functions.iter() {
        let name = function.name.as_deref().unwrap_or_default();
        let start = source
            .find(&format!("fn {name}("))
            .ok_or_else(|| format!("no function {name} in the text"))?;
        regions.push(Region {
            text: start..braces(source, start)?.end,
            when: Condition::any(reached.iter().map(|reach| reach[handle.index()].clone())),
        });
    }
    let mut lines = String::new();
    for constant in macros(&module)? {
        if let Some(default) = constant.default {
            let default = default.replace(MACRO, "");
            lines.extend(["//#define ", &constant.name, " ", &default, "\n"]);
        }
    }
    let mut end = prelude.len();
    let marked = parts.iter().map(|part| {
        let start = end;
        end += part.len();
        let mut text = std::mem::take(&mut lines);
        write_part(source, start..end, &regions, &mut text)?;
        Ok(text)
    });
    marked.collect()
}

// What a condition puts before the name of each constant.
const MACRO: &str = "CP_";

// A part of the text, and the constants that leave it something to do.
struct Region {
    text: Range<usize>,
    when: Condition,
}

// One function's pass over its body.
struct Pass<'a, 'r> {
    source: &'a str,
    // What the constants tell of each of the function's expressions.
    partials: &'a [Partial],
    // The conditions of the regions the pass is in.
    guards: Vec<Condition>,
    calls: Calls,
    regions: &'r mut Vec<Region>,
}

impl Pass<'_, '_> {
    // Returns the constants that leave some text of the last `if` in `block`.
    fn block(&mut self, block: &Block) -> Result<Condition, String> {
        let outer = self.guards.len();
        let mut stays = Condition::ALWAYS;
        for (statement, span) in block.span_iter() {
            match *statement {
                Statement::If {
                    condition,
                    ref accept,
                    ref reject,
                } => match IfText::at(self.source, *span)? {
                    Some(text) if !is_operator(accept, reject) => {
                        let decided = &self.partials[condition.index()];
                        stays = self.branch(decided, (accept, reject), text)?;
                    }
                    _ => {
                        self.block(accept)?;
                        self.block(reject)?;
                    }
                },
                Statement::Call { function, .. } => {
                    let when = Condition::all(self.guards.iter().cloned());
                    self.calls.push((function, when));
                }
                Statement::Block(ref inner) => {
                    self.block(inner)?;
                }
                Statement::Loop {
                    ref body,
                    ref continuing,
                    ..
                } => {
                    self.block(body)?;
                    self.block(continuing)?;
                }
                Statement::Switch { ref cases, .. } => {
                    for case in cases {
                        self.block(&case.body)?;
                    }
                }
                _ => {}
            }
        }
        self.guards.truncate(outer);
        Ok(stays)
    }

    // Returns the constants that leave some text of the `if`.
    fn branch(
        &mut self,
        decided: &Partial,
        (accept, reject): (&Block, &Block),
        text: IfText,
    ) -> Result<Condition, String> {
        let when_accept = decided.fails().inverse().given(&self.guards);
        let when_reject = decided.holds().inverse().given(&self.guards);
        let open = Condition::all([when_accept.clone(), when_reject.clone()]);
        // The statements after a side that always leaves run after the other.
        let when_rest = match (leaves(accept), leaves(reject)) {
            (true, false) => when_reject.clone(),
            (false, true) => when_accept.clone(),
            _ => Condition::ALWAYS,
        };
        self.region(text.head, &open);
        self.side(accept, text.accept, when_accept.clone())?;
        let mut stays = when_accept;
        let mut end = text.end;
        if let Some((or_else, side)) = text.reject {
            end = side.end;
            let is_block = self.source.as_bytes().get(side.start) == Some(&b'{');
            let mut side_stays = self.side(reject, side, when_reject.clone())?;
            if is_block {
                side_stays = Condition::ALWAYS;
            }
            // An `else` whose own `if` leaves no text would take the code
            // after it.
            self.region(or_else, &Condition::all([open, side_stays.clone()]));
            let rejected = Condition::all([when_reject, side_stays]);
            stays = Condition::any([stays, rejected]);
        }
        if !when_rest.is_always() && !text.chained {
            self.region(end..enclosing_end(self.source, end)?, &when_rest);
            self.guards.push(when_rest);
        }
        Ok(stays)
    }

    fn side(
        &mut self,
        block: &Block,
        text: Range<usize>,
        when: Condition,
    ) -> Result<Condition, String> {
        self.region(text, &when);
        self.guards.push(when);
        let stays = self.block(block);
        self.guards.pop();
        stays
    }

    fn region(&mut self, text: Range<usize>, when: &Condition) {
        self.regions.push(Region {
            text,
            when: when.clone(),
        });
    }
}

// Where the parts of an `if` stand in the text.
struct IfText {
    // `if` and its condition.
    head: Range<usize>,
    // The first side with its braces.
    accept: Range<usize>,
    // `else`, and the side after it: a block or another `if`.
    reject: Option<(Range<usize>, Range<usize>)>,
    // It is the side of another `if` itself, where nothing follows it.
    chained: bool,
    end: usize,
}

impl IfText {
    // None for the test that naga makes of a loop's head.
    fn at(source: &str, span: Span) -> Result<Option<Self>, String> {
        let Some(range) = span.to_range() else {
            return Ok(None);
        };
        let after_else = word(source, range.start, "else");
        let start = after_else.as_ref().map_or(range.start, |word| word.end);
        let Some(keyword) = word(source, start, "if") else {
            return Ok(None);
        };
        let accept = braces(source, keyword.end)?;
        let mut parts = Self {
            head: keyword.start..accept.start,
            end: accept.end,
            accept,
            reject: None,
            chained: after_else.is_some(),
        };
        if let Some(or_else) = word(source, parts.end, "else") {
            let side = if let Some(chained) = word(source, or_else.end, "if") {
                let end = Self::at(source, Span::new(chained.start as u32, chained.end as u32))?
                    .map_or(chained.end, |chained| chained.end);
                chained.start..end
            } else {
                braces(source, or_else.end)?
            };
            parts.end = side.end;
            parts.reject = Some((or_else, side));
        }
        Ok(Some(parts))
    }
}

// The word `expected` where it stands next in the text from `from`.
fn word(source: &str, from: usize, expected: &str) -> Option<Range<usize>> {
    let rest = source.get(from..)?;
    let start = from + (rest.len() - rest.trim_start().len());
    let after = source.get(start..)?.strip_prefix(expected)?;
    let whole = !after.starts_with(|next: char| next.is_alphanumeric() || next == '_');
    whole.then(|| start..start + expected.len())
}

// The next block in the text from `from`, with its braces.
fn braces(source: &str, from: usize) -> Result<Range<usize>, String> {
    let open = source
        .bytes()
        .skip(from)
        .position(|byte| byte == b'{')
        .ok_or_else(|| format!("no block after {from}"))?
        + from;
    Ok(open..enclosing_end(source, open + 1)? + 1)
}

// Where the block that `from` stands in closes.
fn enclosing_end(source: &str, from: usize) -> Result<usize, String> {
    let mut depth = 0_u32;
    for (offset, byte) in source.bytes().enumerate().skip(from) {
        match byte {
            b'{' => depth += 1,
            b'}' if depth == 0 => return Ok(offset),
            b'}' => depth -= 1,
            _ => {}
        }
    }
    Err(format!("no end of the block around {from}"))
}

// Writes the text at `part` with a line at each end of the `regions` inside it.
fn write_part(
    source: &str,
    part: Range<usize>,
    regions: &[Region],
    out: &mut String,
) -> Result<(), String> {
    let text_at = |range: Range<usize>| {
        let text = source.get(range.clone());
        text.ok_or_else(|| format!("no whole characters at {range:?}"))
    };
    // Where one region ends and another starts, the end comes first. Of two
    // that start together, the longer one opens first and closes last.
    let mut lines: Vec<(usize, bool, usize, String)> = regions
        .iter()
        .filter(|region| {
            part.contains(&region.text.start)
                && !region.when.is_always()
                && text_at(region.text.clone()).is_ok_and(|text| !text.trim().is_empty())
        })
        .flat_map(|region| {
            let Range { start, end } = region.text;
            let when = region.when.text().replace(MACRO, "");
            [
                (start, true, usize::MAX - end, format!("//#if {when}")),
                (end, false, usize::MAX - start, "//#endif".to_string()),
            ]
        })
        .collect();
    lines.sort_by_key(|&(offset, opens, nesting, _)| (offset, opens, nesting));
    let mut written = part.start;
    for (offset, _, _, line) in lines {
        out.push_str(text_at(written..offset)?.trim_matches([' ', '\n']));
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
        out.push_str(&line);
        out.push('\n');
        written = offset;
    }
    out.push_str(text_at(written..part.end)?.trim_start_matches([' ', '\n']));
    Ok(())
}
