// The template as text: naga's GLSL with its directives and macros in place.

use std::fmt::Write as _;

use naga::{Arena, Expression, Handle, Literal, Module, Scalar, ScalarKind, TypeInner};

use crate::{
    analysis::Analysis,
    condition::Condition,
    definitions::Definitions,
    directives::{Directive, MARKER},
    generate::MacroKind,
};

/// The literal each pipeline constant is written as before it becomes its
/// macro: this plus the constant's index, ten digits long.
const SENTINEL: u32 = 0xC0DE_0000;

/// A pipeline constant as its macro, with the default the shader gives it,
/// and how its uses in the shader's code are written.
pub(crate) struct OverrideMacro {
    pub(crate) name: String,
    pub(crate) kind: MacroKind,
    default: Option<String>,
    index: usize,
    /// Set by the pipeline: its default is a literal. A constant the shader
    /// derives from others is its definition, in `#if` and in code alike.
    pub(crate) settable: bool,
    code: String,
}

pub(crate) fn macros(module: &Module) -> Result<Vec<OverrideMacro>, String> {
    let analysis = Analysis { module };
    let mut found = Vec::new();
    for (handle, constant) in module.overrides.iter() {
        let name = constant
            .name
            .clone()
            .ok_or_else(|| "an unnamed pipeline constant".to_string())?;
        let kind = match module.types[constant.ty].inner {
            TypeInner::Scalar(Scalar {
                kind: ScalarKind::Bool,
                ..
            }) => MacroKind::Bool,
            TypeInner::Scalar(Scalar {
                kind: ScalarKind::Uint,
                ..
            }) => MacroKind::Uint,
            TypeInner::Scalar(Scalar {
                kind: ScalarKind::Sint,
                ..
            }) => MacroKind::Sint,
            TypeInner::Scalar(Scalar {
                kind: ScalarKind::Float,
                ..
            }) => MacroKind::Float,
            ref other => return Err(format!("{name}: a pipeline constant of {other:?}")),
        };
        let default = match constant.init {
            Some(init) => Some(match kind {
                MacroKind::Float => float_text(&module.global_expressions, init)
                    .ok_or_else(|| format!("{name}: a float default the generator cannot write"))?,
                _ => analysis
                    .text(&module.global_expressions, init)
                    .ok_or_else(|| format!("{name}: a default the preprocessor cannot read"))?,
            }),
            None => None,
        };
        let settable = constant
            .init
            .is_none_or(|init| matches!(module.global_expressions[init], Expression::Literal(_)));
        let code = analysis
            .override_code(handle)
            .ok_or_else(|| format!("{name}: a definition GLSL cannot be written from"))?;
        found.push(OverrideMacro {
            name,
            kind,
            default,
            index: handle.index(),
            settable,
            code,
        });
    }
    Ok(found)
}

fn float_text(arena: &Arena<Expression>, expression: Handle<Expression>) -> Option<String> {
    match arena[expression] {
        Expression::Literal(Literal::F32(value)) => Some(format!("{value:?}")),
        Expression::Literal(Literal::AbstractFloat(value)) => Some(format!("{value:?}")),
        _ => None,
    }
}

/// Each pipeline constant in `module`'s bodies as its numbered literal.
/// Errors on a literal already the size of a constant's.
pub(crate) fn mark_constants(module: &mut Module) -> Result<(), String> {
    let count = u32::try_from(module.overrides.len()).unwrap_or(u32::MAX);
    let sentinels = SENTINEL..SENTINEL.saturating_add(count);
    let functions = module.functions.iter_mut().map(|(_, function)| function);
    let entries = module
        .entry_points
        .iter_mut()
        .map(|entry| &mut entry.function);
    for function in functions.chain(entries) {
        for (_, expression) in function.expressions.iter_mut() {
            match *expression {
                Expression::Literal(Literal::U32(value)) if sentinels.contains(&value) => {
                    return Err("a literal the size of a constant's marker".to_string());
                }
                Expression::Override(constant) => {
                    let index = u32::try_from(constant.index()).unwrap_or(u32::MAX);
                    *expression = Expression::Literal(Literal::U32(SENTINEL.saturating_add(index)));
                }
                _ => {}
            }
        }
    }
    Ok(())
}

/// The written GLSL with its markers made directives, its numbered literals
/// made macros, and each macro's default after the `#version` line.
pub(crate) fn finish(
    written: &str,
    directives: &[(Directive, usize)],
    macros: &[OverrideMacro],
) -> Result<String, String> {
    let (version, body) = written
        .split_once('\n')
        .ok_or_else(|| "no #version line".to_string())?;
    let definitions = Definitions::of(directives);
    let mut code = Code {
        macros,
        definitions: &definitions,
        text: String::with_capacity(written.len()),
        used: Vec::new(),
        block_start: 0,
        guarded_function: false,
    };
    let mut lines = body.lines();
    while let Some(line) = lines.next() {
        code.line(line, &mut lines, directives)?;
    }
    let mut out = String::with_capacity(code.text.len() + 2048);
    out.push_str(version);
    out.push('\n');
    for constant in macros {
        if let Some(default) = &constant.default {
            let _ = writeln!(
                out,
                "#ifndef CP_{0}\n#define CP_{0} {1}\n#endif",
                constant.name, default
            );
        }
    }
    for (text, name) in definitions.reached(&code.used) {
        let _ = writeln!(out, "#define {name} {text}");
    }
    out.push_str(&code.text);
    Ok(out)
}

/// The template's code as `finish` writes it, line by line.
struct Code<'m> {
    macros: &'m [OverrideMacro],
    definitions: &'m Definitions,
    text: String,
    /// The definitions that the directives written name.
    used: Vec<String>,
    /// Where the latest top-level block, a function's signature among them,
    /// starts.
    block_start: usize,
    /// Whether the function being written closes a directive.
    guarded_function: bool,
}

impl Code<'_> {
    /// Writes the written `line`, taking from `rest` what a marker covers.
    fn line(
        &mut self,
        line: &str,
        rest: &mut std::str::Lines<'_>,
        directives: &[(Directive, usize)],
    ) -> Result<(), String> {
        let trimmed = line.trim();
        // A marker's own definition: its signature to its closing brace.
        if trimmed.strip_prefix("void ").is_some_and(|signature| {
            signature.starts_with(MARKER.0)
                && signature.contains(MARKER.1)
                && signature.ends_with('{')
        }) {
            skip_function(rest);
            return Ok(());
        }
        if let Some(index) = trimmed
            .strip_prefix(MARKER.0)
            .and_then(|tail| tail.strip_suffix(&format!("{}();", MARKER.1)))
            .and_then(|digits| digits.parse::<usize>().ok())
        {
            let (directive, _) = directives
                .get(index)
                .ok_or_else(|| format!("a marker {index} without a directive"))?;
            self.directive(directive, rest);
            return Ok(());
        }
        if !line.starts_with(char::is_whitespace) && line.ends_with('{') {
            self.block_start = self.text.len();
        }
        let macros = self.macros;
        let in_code = |index: usize| -> Option<String> {
            let constant = macros.iter().find(|constant| constant.index == index)?;
            Some(constant.code.clone())
        };
        self.text.push_str(&with_macros(line, &in_code));
        self.text.push('\n');
        if self.guarded_function && line == "}" {
            self.text.push_str("#endif\n");
            self.guarded_function = false;
        }
        Ok(())
    }

    /// Writes `directive` where its marker stood.
    fn directive(&mut self, directive: &Directive, rest: &mut std::str::Lines<'_>) {
        match directive {
            // A function the entry point never calls goes whole.
            Directive::Function(when) if when.is_never() => {
                self.text.truncate(self.block_start);
                skip_function(rest);
            }
            Directive::Function(when) => {
                let opening = self.opening(when);
                self.text.insert_str(self.block_start, &opening);
                self.guarded_function = true;
            }
            Directive::If(when) => {
                let opening = self.opening(when);
                self.text.push_str(&opening);
            }
            Directive::EndIf => self.text.push_str("#endif\n"),
        }
    }

    fn opening(&mut self, when: &Condition) -> String {
        let text = when.text();
        match self.definitions.name(&text) {
            Some(name) => {
                self.used.push(name.to_string());
                format!("#if {name}\n")
            }
            None => format!("#if {text}\n"),
        }
    }
}

/// Takes the lines of a function up to its closing brace.
fn skip_function(lines: &mut std::str::Lines<'_>) {
    for line in lines.by_ref() {
        if line == "}" {
            break;
        }
    }
}

/// `line` with each numbered literal written as its constant's macro.
fn with_macros(line: &str, in_code: &dyn Fn(usize) -> Option<String>) -> String {
    let mut out = String::with_capacity(line.len());
    let bytes = line.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        let start = index;
        while index < bytes.len() && bytes[index].is_ascii_digit() {
            index += 1;
        }
        if index > start {
            let digits = &line[start..index];
            let replaced = (index < bytes.len() && bytes[index] == b'u')
                .then(|| digits.parse::<u64>().ok())
                .flatten()
                .and_then(|value| value.checked_sub(u64::from(SENTINEL)))
                .filter(|offset| *offset < 0x1_0000)
                .and_then(|offset| in_code(offset as usize));
            match replaced {
                Some(text) => {
                    out.push_str(&text);
                    index += 1;
                }
                None => out.push_str(digits),
            }
            continue;
        }
        let character = line[index..].chars().next().unwrap_or(' ');
        out.push(character);
        index += character.len_utf8();
    }
    out
}
