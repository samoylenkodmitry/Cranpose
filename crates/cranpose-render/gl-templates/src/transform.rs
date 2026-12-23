// Puts each side of an `if` that the constants can rule out under a directive,
// and each function under the constants that leave a call to it.

use std::collections::BTreeMap;

use naga::{Block, Expression, Function, Handle, Module, Span, Statement};

use crate::{
    analysis::Analysis,
    condition::{all_of, any_of, not},
    definitions::Definitions,
    directives::{Directives, FUNCTION_GUARD, is_marker},
    partial::Partial,
};

/// The preprocessor conditions under which each side of an `if` can run.
struct Plan {
    accept: String,
    reject: String,
}

/// The preprocessor conditions under which `condition` can be true and can
/// be false, or none when no constants decide it.
fn plan(partials: &[Partial], condition: Handle<Expression>) -> Option<Plan> {
    let condition = &partials[condition.index()];
    (condition.known != "0").then(|| Plan {
        accept: not(&condition.fails()),
        reject: not(&condition.holds()),
    })
}

/// One function's pass over its body: each side of an `if` that the
/// constants can rule out goes under a directive, and each call is noted
/// with the conditions of the directives around it.
struct Transform<'a, 'd> {
    /// What the preprocessor can tell of each of the function's expressions.
    partials: Vec<Partial>,
    directives: &'a mut Directives<'d>,
    /// The conditions of the sides the pass is in.
    guards: Vec<String>,
    calls: Vec<(Handle<Function>, String)>,
}

impl<'a, 'd> Transform<'a, 'd> {
    fn new(
        analysis: &'a Analysis<'a>,
        function: &'a Function,
        directives: &'a mut Directives<'d>,
        definitions: &mut Definitions,
    ) -> Self {
        Self {
            partials: analysis.partials(function, definitions),
            directives,
            guards: Vec::new(),
            calls: Vec::new(),
        }
    }

    fn block(&mut self, block: &Block) -> Block {
        let mut out = Block::with_capacity(block.len());
        for (statement, span) in block.span_iter() {
            let span = *span;
            let statement = match *statement {
                Statement::If {
                    condition,
                    ref accept,
                    ref reject,
                } => {
                    let plan = plan(&self.partials, condition);
                    let (when_accept, when_reject) = match plan {
                        Some(plan) => (plan.accept, plan.reject),
                        None => ("1".to_string(), "1".to_string()),
                    };
                    Statement::If {
                        condition,
                        accept: self.side(accept, &when_accept, span),
                        reject: self.side(reject, &when_reject, span),
                    }
                }
                Statement::Call { function, .. } => {
                    let when = all_of(self.guards.iter().map(String::as_str));
                    self.calls.push((function, when));
                    statement.clone()
                }
                Statement::Block(ref inner) => Statement::Block(self.block(inner)),
                Statement::Loop {
                    ref body,
                    ref continuing,
                    break_if,
                } => Statement::Loop {
                    body: self.block(body),
                    continuing: self.block(continuing),
                    break_if,
                },
                Statement::Switch {
                    selector,
                    ref cases,
                } => Statement::Switch {
                    selector,
                    cases: cases
                        .iter()
                        .map(|case| naga::SwitchCase {
                            value: case.value,
                            body: self.block(&case.body),
                            fall_through: case.fall_through,
                        })
                        .collect(),
                },
                ref other => other.clone(),
            };
            out.push(statement, span);
        }
        out
    }

    /// A side of an `if` under the preprocessor condition `when`: kept
    /// whole for "1", emptied for "0".
    fn side(&mut self, block: &Block, when: &str, span: Span) -> Block {
        if when == "0" {
            return Block::new();
        }
        if when == "1" {
            return self.block(block);
        }
        self.guards.push(when.to_string());
        let inner = self.block(block);
        self.guards.pop();
        if inner.is_empty() {
            return inner;
        }
        let mut out = Block::with_capacity(inner.len() + 2);
        out.push(self.directives.directive(format!("#if {when}")), span);
        for (statement, span) in inner.span_into_iter() {
            out.push(statement, span);
        }
        out.push(self.directives.directive("#endif".to_string()), span);
        out
    }
}

/// Under which constants the entry point `root` calls each function of
/// `module`, by handle index, from the calls each body makes in [`bodies`]
/// order; "0" for one it never calls. naga lets a function call only those
/// before it, so a function's callers are all known once the ones after it
/// are.
fn reachability(
    module: &Module,
    calls: &[Vec<(Handle<Function>, String)>],
    root: usize,
    definitions: &mut Definitions,
) -> Vec<String> {
    let count = module.functions.len();
    let mut terms: Vec<Vec<String>> = vec![Vec::new(); count];
    for (callee, when) in calls.get(count + root).into_iter().flatten() {
        terms[callee.index()].push(when.clone());
    }
    let mut reach = vec![String::new(); count];
    for index in (0..count).rev() {
        reach[index] = definitions.name(any_of(terms[index].iter().map(String::as_str)));
        for (callee, when) in &calls[index] {
            let term = all_of([reach[index].as_str(), when.as_str()].into_iter());
            terms[callee.index()].push(term);
        }
    }
    reach
}

/// The text of each directive the module's bodies take, and of each
/// function's condition, in the order their markers are made; and the
/// condition under which the entry point `root` calls each function.
pub(crate) fn directives(
    analysis: &Analysis<'_>,
    root: usize,
    definitions: &mut Definitions,
) -> (Vec<String>, Vec<String>) {
    let mut collected = Directives::Collect(Vec::new());
    let calls: Vec<Vec<(Handle<Function>, String)>> = bodies(analysis.module)
        .map(|function| {
            let mut pass = Transform::new(analysis, function, &mut collected, definitions);
            pass.block(&function.body);
            pass.calls
        })
        .collect();
    let reach = reachability(analysis.module, &calls, root, definitions);
    let mut texts = match collected {
        Directives::Collect(texts) => texts,
        Directives::Apply(_) => Vec::new(),
    };
    for when in &reach {
        let text = format!("{FUNCTION_GUARD}{when}");
        if when != "1" && !texts.contains(&text) {
            texts.push(text);
        }
    }
    (texts, reach)
}

/// Puts the directives in `module`'s bodies as calls of their `markers`,
/// and each function under the condition `reach` gives it.
pub(crate) fn rewrite(
    module: &mut Module,
    analysis: &Analysis<'_>,
    reach: &[String],
    markers: &BTreeMap<String, Handle<Function>>,
    definitions: &mut Definitions,
) {
    let mut apply = Directives::Apply(markers);
    let bodies: Vec<Block> = bodies(analysis.module)
        .map(|function| {
            Transform::new(analysis, function, &mut apply, definitions).block(&function.body)
        })
        .collect();
    let mut rewritten = bodies.into_iter().enumerate().map(|(index, body)| {
        match reach.get(index).filter(|when| *when != "1") {
            Some(when) => {
                let mut guarded = Block::with_capacity(body.len() + 1);
                guarded.push(
                    apply.directive(format!("{FUNCTION_GUARD}{when}")),
                    Span::UNDEFINED,
                );
                for (statement, span) in body.span_into_iter() {
                    guarded.push(statement, span);
                }
                guarded
            }
            None => body,
        }
    });
    let functions = module
        .functions
        .iter_mut()
        .map(|(_, function)| function)
        .filter(|function| !function.name.as_deref().is_some_and(is_marker));
    let entries = module
        .entry_points
        .iter_mut()
        .map(|entry| &mut entry.function);
    for function in functions.chain(entries) {
        if let Some(body) = rewritten.next() {
            function.body = body;
        }
    }
}

/// The module's function bodies, functions first, then the entry points,
/// leaving the marker functions out.
pub(crate) fn bodies(module: &Module) -> impl Iterator<Item = &Function> {
    module
        .functions
        .iter()
        .map(|(_, function)| function)
        .filter(|function| !function.name.as_deref().is_some_and(is_marker))
        .chain(module.entry_points.iter().map(|entry| &entry.function))
}
