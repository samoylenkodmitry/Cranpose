// Puts each side of an `if` that the constants can rule out under a directive,
// and each function under the constants that leave a call to it.

use std::collections::BTreeMap;

use naga::{Block, Function, Handle, Module, Span, Statement};

use crate::{
    condition::Condition,
    directives::{Directive, Directives, is_marker},
    evaluation::Validated,
    partial::Partial,
};

// Whether nothing runs after `block`, whichever way through it is taken. A
// `discard` is no end: a function that ends in one still needs its `return`.
pub(crate) fn leaves(block: &Block) -> bool {
    match block.last() {
        Some(Statement::Return { .. } | Statement::Break | Statement::Continue) => true,
        Some(Statement::Block(inner)) => leaves(inner),
        Some(Statement::If { accept, reject, .. }) => leaves(accept) && leaves(reject),
        _ => false,
    }
}

// Whether an `if` with these sides is naga's form of `a && b` or `a || b`: each
// side works out one value and stores it to the same local. `simplify` makes
// it the operator again.
pub(crate) fn is_operator(accept: &Block, reject: &Block) -> bool {
    let stored = |block: &Block| {
        let (last, before) = block.split_last()?;
        let Statement::Store { pointer, .. } = *last else {
            return None;
        };
        let works_out = |statement: &Statement| match statement {
            Statement::Emit(_) | Statement::Call { .. } => true,
            Statement::If { accept, reject, .. } => is_operator(accept, reject),
            _ => false,
        };
        before.iter().all(works_out).then_some(pointer)
    };
    stored(accept).is_some_and(|local| stored(reject) == Some(local))
}

pub(crate) type Calls = Vec<(Handle<Function>, Condition)>;

/// One function's pass over its body: each side of an `if` that the
/// constants can rule out goes under a directive, and each call is noted
/// with the conditions of the directives around it.
struct Transform<'a, 'd> {
    /// What the preprocessor can tell of each of the function's expressions.
    partials: &'a [Partial],
    directives: &'a mut Directives<'d>,
    /// The conditions of the directives the pass is in.
    guards: Vec<Condition>,
    calls: Calls,
}

impl<'a, 'd> Transform<'a, 'd> {
    fn new(partials: &'a [Partial], directives: &'a mut Directives<'d>) -> Self {
        Self {
            partials,
            directives,
            guards: Vec::new(),
            calls: Vec::new(),
        }
    }

    fn block(&mut self, block: &Block) -> Block {
        let mut out = Block::with_capacity(block.len());
        // The directives open over the statements after a side that leaves.
        let outer = self.guards.len();
        let last = block.len().saturating_sub(1);
        for (index, (statement, span)) in block.span_iter().enumerate() {
            let span = *span;
            let mut when_rest = Condition::ALWAYS;
            let statement = match *statement {
                Statement::If {
                    condition,
                    ref accept,
                    ref reject,
                } if is_operator(accept, reject) => Statement::If {
                    condition,
                    accept: self.block(accept),
                    reject: self.block(reject),
                },
                Statement::If {
                    condition,
                    ref accept,
                    ref reject,
                } => {
                    let decided = &self.partials[condition.index()];
                    let when_accept = decided.fails().inverse().given(&self.guards);
                    let when_reject = decided.holds().inverse().given(&self.guards);
                    when_rest = match (leaves(accept), leaves(reject)) {
                        (true, false) => when_reject.clone(),
                        (false, true) => when_accept.clone(),
                        _ => when_rest,
                    };
                    Statement::If {
                        condition,
                        accept: self.side(accept, when_accept, span),
                        reject: self.side(reject, when_reject, span),
                    }
                }
                Statement::Call { function, .. } => {
                    let when = Condition::all(self.guards.iter().cloned());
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
            if when_rest.is_never() {
                break;
            }
            if !when_rest.is_always() && index != last {
                out.push(self.directives.take(Directive::If(when_rest.clone())), span);
                self.guards.push(when_rest);
            }
        }
        while self.guards.len() > outer {
            self.guards.pop();
            out.push(self.directives.take(Directive::EndIf), Span::UNDEFINED);
        }
        out
    }

    /// A side of an `if` under the preprocessor condition `when`: kept whole
    /// where that always holds, emptied where it never does.
    fn side(&mut self, block: &Block, when: Condition, span: Span) -> Block {
        if when.is_never() {
            return Block::new();
        }
        if when.is_always() {
            return self.block(block);
        }
        self.guards.push(when.clone());
        let inner = self.block(block);
        self.guards.pop();
        if inner.is_empty() {
            return inner;
        }
        let mut out = Block::with_capacity(inner.len() + 2);
        out.push(self.directives.take(Directive::If(when)), span);
        for (statement, span) in inner.span_into_iter() {
            out.push(statement, span);
        }
        out.push(self.directives.take(Directive::EndIf), span);
        out
    }
}

// The most tests of a condition a function is put under; a longer one keeps
// the function in every template.
const MAX_REACH_TESTS: usize = 64;

/// Under which constants the entry point `root` calls each function of
/// `module`, by handle index, from the calls each body makes in
/// [`Validated::bodies`] order. naga lets a function call only those before
/// it, so a function's callers are all known once the ones after it are.
pub(crate) fn reachability(module: &Module, calls: &[Calls], root: usize) -> Vec<Condition> {
    let count = module.functions.len();
    let mut terms: Vec<Vec<Condition>> = vec![Vec::new(); count];
    for (callee, when) in calls.get(count + root).into_iter().flatten() {
        terms[callee.index()].push(when.clone());
    }
    let mut reach = vec![Condition::NEVER; count];
    for index in (0..count).rev() {
        let called = Condition::any(terms[index].drain(..));
        reach[index] = if called.tests() > MAX_REACH_TESTS {
            Condition::ALWAYS
        } else {
            called
        };
        for (callee, when) in &calls[index] {
            let term = Condition::all([reach[index].clone(), when.clone()]);
            terms[callee.index()].push(term);
        }
    }
    reach
}

/// The directives the module's bodies take, each with how often, in the
/// order their markers are made; and the condition under which the entry
/// point `root` calls each function.
pub(crate) fn directives(
    shader: &Validated<'_>,
    partials: &[Vec<Partial>],
    root: usize,
) -> (Vec<(Directive, usize)>, Vec<Condition>) {
    let mut collected = Directives::Collect(Vec::new());
    let calls: Vec<Calls> = shader
        .bodies()
        .zip(partials)
        .map(|((function, _), partials)| {
            let mut pass = Transform::new(partials, &mut collected);
            pass.block(&function.body);
            pass.calls
        })
        .collect();
    let reach = reachability(shader.module, &calls, root);
    for when in reach.iter().filter(|when| !when.is_always()) {
        collected.take(Directive::Function(when.clone()));
    }
    let directives = match collected {
        Directives::Collect(directives) => directives,
        Directives::Apply(_) => Vec::new(),
    };
    (directives, reach)
}

/// Puts the directives in `module`'s bodies as calls of their `markers`,
/// and each function under the condition `reach` gives it.
pub(crate) fn rewrite(
    module: &mut Module,
    shader: &Validated<'_>,
    partials: &[Vec<Partial>],
    reach: &[Condition],
    markers: &BTreeMap<Directive, Handle<Function>>,
) {
    let mut apply = Directives::Apply(markers);
    let bodies: Vec<Block> = shader
        .bodies()
        .zip(partials)
        .map(|((function, _), partials)| Transform::new(partials, &mut apply).block(&function.body))
        .collect();
    let mut rewritten = bodies.into_iter().enumerate().map(|(index, body)| {
        match reach.get(index).filter(|when| !when.is_always()) {
            Some(when) => {
                let mut guarded = Block::with_capacity(body.len() + 1);
                guarded.push(
                    apply.take(Directive::Function(when.clone())),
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
