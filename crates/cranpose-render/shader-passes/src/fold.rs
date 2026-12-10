//! A pipeline's stage specialized by its override constants and folded: a
//! branch its constants decide is replaced by the one it takes, and the
//! functions only the other called are dropped, so the driver compiles the
//! code the stage draws with and nothing else.
//!
//! The shape shader's variants guard each kind's code with conditions such
//! as `DRAWS_ARCS & (kind == ARC)`: once `DRAWS_ARCS` is a constant `false`,
//! naga keeps the branch, since its other side is known only at run time,
//! and every driver parsed and compiled the arc, line and gradient code of a
//! plain rect fill before folding it away. Folded, that fill's vertex stage
//! is 12.6 KB of SPIR-V instead of 36 KB, and on a Mate 20 X the gauntlet's
//! shape pipelines compiled in about 45 ms instead of 70.

use naga::{
    BinaryOperator as Op, Block, Expression, Function, Handle, Literal, MathFunction, Module,
    ScalarKind, Statement, UnaryOperator,
};

/// A value the constants decide.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Value {
    Bool(bool),
    U32(u32),
    I32(i32),
    F32(f32),
}

impl Value {
    /// The literal holding this value.
    pub(crate) fn literal(self) -> Literal {
        match self {
            Self::Bool(value) => Literal::Bool(value),
            Self::U32(value) => Literal::U32(value),
            Self::I32(value) => Literal::I32(value),
            Self::F32(value) => Literal::F32(value),
        }
    }

    fn of(literal: &Literal) -> Option<Self> {
        match *literal {
            Literal::Bool(value) => Some(Self::Bool(value)),
            Literal::U32(value) => Some(Self::U32(value)),
            Literal::I32(value) => Some(Self::I32(value)),
            Literal::F32(value) if value.is_finite() => Some(Self::F32(value)),
            _ => None,
        }
    }

    fn int(self) -> Option<i64> {
        match self {
            Self::U32(value) => Some(i64::from(value)),
            Self::I32(value) => Some(i64::from(value)),
            Self::Bool(_) | Self::F32(_) => None,
        }
    }

    /// `number` as this value's type, wrapping as the GPU does.
    fn like(self, number: i64) -> Self {
        match self {
            Self::U32(_) => Self::U32(number as u32),
            Self::I32(_) => Self::I32(number as i32),
            Self::Bool(_) => Self::Bool(number != 0),
            Self::F32(_) => Self::F32(number as f32),
        }
    }
}

/// The value one side gives a logical operator whatever the other holds.
fn decisive(op: Op, left: Option<Value>, right: Option<Value>) -> Option<Value> {
    let decides = |value| left == Some(Value::Bool(value)) || right == Some(Value::Bool(value));
    match op {
        Op::LogicalAnd | Op::And if decides(false) => Some(Value::Bool(false)),
        Op::LogicalOr | Op::InclusiveOr if decides(true) => Some(Value::Bool(true)),
        _ => None,
    }
}

fn logical(op: Op, a: bool, b: bool) -> Option<bool> {
    match op {
        Op::LogicalAnd | Op::And => Some(a & b),
        Op::LogicalOr | Op::InclusiveOr => Some(a | b),
        Op::ExclusiveOr | Op::NotEqual => Some(a ^ b),
        Op::Equal => Some(a == b),
        _ => None,
    }
}

fn compare(op: Op, a: i64, b: i64) -> Option<bool> {
    match op {
        Op::Equal => Some(a == b),
        Op::NotEqual => Some(a != b),
        Op::Less => Some(a < b),
        Op::LessEqual => Some(a <= b),
        Op::Greater => Some(a > b),
        Op::GreaterEqual => Some(a >= b),
        _ => None,
    }
}

fn arithmetic(op: Op, a: i64, b: i64) -> Option<i64> {
    match op {
        Op::And => Some(a & b),
        Op::InclusiveOr => Some(a | b),
        Op::ExclusiveOr => Some(a ^ b),
        Op::Add => Some(a.wrapping_add(b)),
        Op::Subtract => Some(a.wrapping_sub(b)),
        Op::Multiply => Some(a.wrapping_mul(b)),
        // A shift takes its amount modulo the width, as the GPU does.
        Op::ShiftLeft => Some(a << (b & 31)),
        Op::ShiftRight => Some(a >> (b & 31)),
        _ => None,
    }
}

#[expect(
    clippy::float_cmp,
    reason = "exact WGSL f32 equality during constant folding"
)]
fn compare_f32(op: Op, a: f32, b: f32) -> Option<bool> {
    match op {
        Op::Equal => Some(a == b),
        Op::NotEqual => Some(a != b),
        Op::Less => Some(a < b),
        Op::LessEqual => Some(a <= b),
        Op::Greater => Some(a > b),
        Op::GreaterEqual => Some(a >= b),
        _ => None,
    }
}

fn arithmetic_f32(op: Op, a: f32, b: f32) -> Option<f32> {
    let value = match op {
        Op::Add => a + b,
        Op::Subtract => a - b,
        Op::Multiply => a * b,
        _ => return None,
    };
    value.is_finite().then_some(value)
}

fn binary(op: Op, left: Option<Value>, right: Option<Value>) -> Option<Value> {
    if let Some(value) = decisive(op, left, right) {
        return Some(value);
    }
    let (left, right) = (left?, right?);
    if let (Value::Bool(a), Value::Bool(b)) = (left, right) {
        return logical(op, a, b).map(Value::Bool);
    }
    if let (Value::F32(a), Value::F32(b)) = (left, right) {
        return compare_f32(op, a, b)
            .map(Value::Bool)
            .or_else(|| arithmetic_f32(op, a, b).map(Value::F32));
    }
    let (a, b) = (left.int()?, right.int()?);
    compare(op, a, b)
        .map(Value::Bool)
        .or_else(|| arithmetic(op, a, b).map(|number| left.like(number)))
}

fn extreme(fun: MathFunction, a: Option<Value>, b: Option<Value>) -> Option<Value> {
    let (a, b) = (a?, b?);
    if let (Value::F32(x), Value::F32(y)) = (a, b) {
        let out = if fun == MathFunction::Max {
            x.max(y)
        } else {
            x.min(y)
        };
        return out.is_finite().then_some(Value::F32(out));
    }
    let (x, y) = (a.int()?, b.int()?);
    Some(a.like(if fun == MathFunction::Max {
        x.max(y)
    } else {
        x.min(y)
    }))
}

fn clamp_value(a: Option<Value>, lo: Option<Value>, hi: Option<Value>) -> Option<Value> {
    match (a?, lo?, hi?) {
        (Value::F32(x), Value::F32(min), Value::F32(max)) if min <= max => {
            let out = x.clamp(min, max);
            out.is_finite().then_some(Value::F32(out))
        }
        (a, lo, hi) => {
            let (x, min, max) = (a.int()?, lo.int()?, hi.int()?);
            (min <= max).then(|| a.like(x.clamp(min, max)))
        }
    }
}

fn cast(value: Value, kind: ScalarKind) -> Option<Value> {
    if let Value::F32(v) = value {
        return match kind {
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "non-negative integral f32 within u32 range checked by guard"
            )]
            ScalarKind::Uint if v >= 0.0 && v.fract() == 0.0 && v <= u32::MAX as f32 => {
                Some(Value::U32(v as u32))
            }
            #[expect(
                clippy::cast_possible_truncation,
                reason = "integral f32 within i32 range checked by guard"
            )]
            ScalarKind::Sint
                if v.fract() == 0.0 && v >= i32::MIN as f32 && v <= i32::MAX as f32 =>
            {
                Some(Value::I32(v as i32))
            }
            ScalarKind::Float => Some(Value::F32(v)),
            _ => None,
        };
    }
    let number = match value {
        Value::Bool(value) => i64::from(value),
        other => other.int()?,
    };
    match kind {
        ScalarKind::Uint => Some(Value::U32(number as u32)),
        ScalarKind::Sint => Some(Value::I32(number as i32)),
        ScalarKind::Bool => Some(Value::Bool(number != 0)),
        #[expect(
            clippy::cast_possible_truncation,
            reason = "round-trip check verifies f32 represents integer without loss"
        )]
        ScalarKind::Float => {
            let floated = number as f32;
            (floated as i64 == number).then_some(Value::F32(floated))
        }
        _ => None,
    }
}

type CallSite<'a> = (Handle<Function>, &'a [Handle<Expression>]);

// Collects `Call` statements inside `block` indexed by their `result` handle.
fn collect_calls<'a>(block: &'a Block, out: &mut [Option<CallSite<'a>>]) {
    for statement in block {
        match statement {
            Statement::Call {
                function,
                arguments,
                result: Some(result),
            } => {
                if let Some(slot) = out.get_mut(result.index()) {
                    *slot = Some((*function, arguments.as_slice()));
                }
            }
            Statement::Block(inner) => collect_calls(inner, out),
            Statement::If { accept, reject, .. } => {
                collect_calls(accept, out);
                collect_calls(reject, out);
            }
            Statement::Loop {
                body, continuing, ..
            } => {
                collect_calls(body, out);
                collect_calls(continuing, out);
            }
            Statement::Switch { cases, .. } => {
                for case in cases {
                    collect_calls(&case.body, out);
                }
            }
            _ => {}
        }
    }
}

// The return expression of a pure single-return helper whose body consists
// solely of `Emit` statements, pure nested `Call`s, and a trailing `Return`.
fn pure_return_expr(function: &Function) -> Option<Handle<Expression>> {
    let mut returned = None;
    for statement in &function.body {
        match *statement {
            Statement::Emit(_)
            | Statement::Call {
                result: Some(_), ..
            } => {}
            Statement::Return { value: Some(expr) } => {
                returned = Some(expr);
                break;
            }
            _ => return None,
        }
    }
    returned
}

#[derive(Clone, Copy)]
enum LocalWrite {
    None,
    Once(Handle<Expression>),
    Multiple,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum WriteScope {
    Unconditional,
    Conditional,
}

fn record_local_writes(
    function: &Function,
    block: &Block,
    scope: WriteScope,
    writes: &mut [LocalWrite],
) {
    for statement in block {
        match statement {
            Statement::Store { pointer, value } => {
                if let Expression::LocalVariable(local) = function.expressions[*pointer] {
                    let slot = &mut writes[local.index()];
                    *slot = match (*slot, scope) {
                        (LocalWrite::None, WriteScope::Unconditional) => LocalWrite::Once(*value),
                        _ => LocalWrite::Multiple,
                    };
                }
            }
            Statement::Call { arguments, .. } => {
                for &arg in arguments {
                    if let Expression::LocalVariable(local) = function.expressions[arg] {
                        writes[local.index()] = LocalWrite::Multiple;
                    }
                }
            }
            Statement::Block(inner) => record_local_writes(function, inner, scope, writes),
            Statement::If { accept, reject, .. } => {
                record_local_writes(function, accept, WriteScope::Conditional, writes);
                record_local_writes(function, reject, WriteScope::Conditional, writes);
            }
            Statement::Loop {
                body, continuing, ..
            } => {
                record_local_writes(function, body, WriteScope::Conditional, writes);
                record_local_writes(function, continuing, WriteScope::Conditional, writes);
            }
            Statement::Switch { cases, .. } => {
                for case in cases {
                    record_local_writes(function, &case.body, WriteScope::Conditional, writes);
                }
            }
            _ => {}
        }
    }
}

struct EvalContext<'a> {
    module: &'a Module,
    callees: &'a naga::Arena<Function>,
    function: &'a Function,
    args: &'a [Option<Value>],
    calls: &'a [Option<CallSite<'a>>],
    local_writes: &'a [LocalWrite],
    depth: u8,
}

fn eval_load(
    ctx: &EvalContext<'_>,
    values: &[Option<Value>],
    handle: Handle<Expression>,
    pointer: Handle<Expression>,
) -> Option<Value> {
    let Expression::LocalVariable(local) = ctx.function.expressions[pointer] else {
        return None;
    };
    match ctx.local_writes[local.index()] {
        LocalWrite::Once(stored)
            if ctx.function.local_variables[local].init.is_none()
                && stored.index() < handle.index() =>
        {
            values[stored.index()]
        }
        LocalWrite::None => ctx.function.local_variables[local]
            .init
            .filter(|init| init.index() < handle.index())
            .and_then(|init| values[init.index()]),
        _ => None,
    }
}

fn eval_unary(op: UnaryOperator, operand: Option<Value>) -> Option<Value> {
    match (op, operand) {
        (UnaryOperator::LogicalNot, Some(Value::Bool(v))) => Some(Value::Bool(!v)),
        (UnaryOperator::Negate, Some(Value::F32(v))) => Some(Value::F32(-v)),
        (UnaryOperator::Negate, Some(Value::I32(v))) => v.checked_neg().map(Value::I32),
        _ => None,
    }
}

fn eval_math(
    fun: MathFunction,
    values: &[Option<Value>],
    arg: Handle<Expression>,
    arg1: Option<Handle<Expression>>,
    arg2: Option<Handle<Expression>>,
) -> Option<Value> {
    match (fun, arg1, arg2) {
        (MathFunction::Max | MathFunction::Min, Some(arg1), _) => {
            extreme(fun, values[arg.index()], values[arg1.index()])
        }
        (MathFunction::Clamp, Some(lo), Some(hi)) => {
            clamp_value(values[arg.index()], values[lo.index()], values[hi.index()])
        }
        _ => None,
    }
}

fn eval_call(
    ctx: &EvalContext<'_>,
    values: &[Option<Value>],
    handle: Handle<Expression>,
) -> Option<Value> {
    if ctx.depth == 0 {
        return None;
    }
    let (callee_handle, call_args) = ctx.calls[handle.index()]?;
    let callee = ctx.callees.try_get(callee_handle).ok()?;
    let ret = pure_return_expr(callee)?;
    let eval_args: Vec<Option<Value>> = call_args.iter().map(|&arg| values[arg.index()]).collect();
    let callee_values =
        decided_with_callees(ctx.module, ctx.callees, callee, &eval_args, ctx.depth - 1);
    callee_values[ret.index()]
}

fn eval_expression(
    ctx: &EvalContext<'_>,
    values: &[Option<Value>],
    handle: Handle<Expression>,
    expression: &Expression,
) -> Option<Value> {
    match *expression {
        Expression::Literal(ref literal) => Value::of(literal),
        Expression::FunctionArgument(index) => ctx.args.get(index as usize).copied().flatten(),
        Expression::Constant(constant) => {
            match ctx.module.global_expressions[ctx.module.constants[constant].init] {
                Expression::Literal(ref literal) => Value::of(literal),
                _ => None,
            }
        }
        Expression::Load { pointer } => eval_load(ctx, values, handle, pointer),
        Expression::Unary { op, expr } => eval_unary(op, values[expr.index()]),
        Expression::Binary { op, left, right } => {
            binary(op, values[left.index()], values[right.index()])
        }
        Expression::Select {
            condition,
            accept,
            reject,
        } => match values[condition.index()] {
            Some(Value::Bool(true)) => values[accept.index()],
            Some(Value::Bool(false)) => values[reject.index()],
            _ => None,
        },
        Expression::As { expr, target } => {
            values[expr.index()].and_then(|value| cast(value, target.kind))
        }
        Expression::Math {
            fun,
            arg,
            arg1,
            arg2,
            ..
        } => eval_math(fun, values, arg, arg1, arg2),
        Expression::CallResult(_) => eval_call(ctx, values, handle),
        _ => None,
    }
}

fn decided_with_callees(
    module: &Module,
    callees: &naga::Arena<Function>,
    function: &Function,
    args: &[Option<Value>],
    depth: u8,
) -> Vec<Option<Value>> {
    let mut calls = vec![None; function.expressions.len()];
    if depth > 0 {
        collect_calls(&function.body, &mut calls);
    }
    let mut local_writes = vec![LocalWrite::None; function.local_variables.len()];
    record_local_writes(
        function,
        &function.body,
        WriteScope::Unconditional,
        &mut local_writes,
    );
    let ctx = EvalContext {
        module,
        callees,
        function,
        args,
        calls: &calls,
        local_writes: &local_writes,
        depth,
    };
    let mut values: Vec<Option<Value>> = Vec::with_capacity(function.expressions.len());
    for (handle, expression) in function.expressions.iter() {
        values.push(eval_expression(&ctx, &values, handle, expression));
    }
    values
}

/// The value of each of `function`'s expressions that constants decide,
/// by handle: an expression refers only to earlier ones.
pub(crate) fn decided(module: &Module, function: &Function) -> Vec<Option<Value>> {
    decided_with_callees(module, &module.functions, function, &[], 4)
}

/// Whether nothing after `statement` in its block runs.
fn ends(statement: &Statement) -> bool {
    match statement {
        Statement::Return { .. } | Statement::Kill | Statement::Break | Statement::Continue => true,
        Statement::Block(block) => block.last().is_some_and(ends),
        _ => false,
    }
}

fn single_local_store(
    expressions: &naga::Arena<Expression>,
    block: &Block,
) -> Option<(
    Handle<naga::LocalVariable>,
    Handle<Expression>,
    Handle<Expression>,
)> {
    let mut store = None;
    for statement in block {
        match *statement {
            Statement::Emit(_) => {}
            Statement::Store { pointer, value } if store.is_none() => {
                let Expression::LocalVariable(local) = expressions[pointer] else {
                    return None;
                };
                store = Some((local, pointer, value));
            }
            _ => return None,
        }
    }
    store
}

// Collapses Naga's lowered short-circuit `if` storing into one bool local when
// both paths write the same constant or reduce directly to `condition`.
fn collapse_branch_store(
    expressions: &naga::Arena<Expression>,
    values: &[Option<Value>],
    condition: Handle<Expression>,
    accept: &Block,
    reject: &Block,
) -> Option<Statement> {
    let (acc_local, acc_ptr, acc_val) = single_local_store(expressions, accept)?;
    let (rej_local, rej_ptr, rej_val) = single_local_store(expressions, reject)?;
    if acc_local != rej_local {
        return None;
    }
    let (Some(left), Some(right)) = (values[acc_val.index()], values[rej_val.index()]) else {
        return None;
    };
    if left == right {
        if !evaluated_in_place(&expressions[rej_val]) {
            return Some(Statement::Store {
                pointer: rej_ptr,
                value: rej_val,
            });
        }
        if !evaluated_in_place(&expressions[acc_val]) {
            return Some(Statement::Store {
                pointer: acc_ptr,
                value: acc_val,
            });
        }
        return None;
    }
    match (left, right) {
        (Value::Bool(true), Value::Bool(false)) => Some(Statement::Store {
            pointer: rej_ptr,
            value: condition,
        }),
        (Value::Bool(false), Value::Bool(true)) => match expressions[condition] {
            Expression::Unary {
                op: UnaryOperator::LogicalNot,
                expr,
            } => Some(Statement::Store {
                pointer: rej_ptr,
                value: expr,
            }),
            _ => None,
        },
        _ => None,
    }
}

/// `block` with each branch its constants decide replaced by the side it
/// takes, and nothing after a statement that leaves it.
fn fold_block(
    expressions: &naga::Arena<Expression>,
    block: Block,
    values: &[Option<Value>],
    changed: &mut bool,
) -> Block {
    let mut folded = Block::with_capacity(block.len());
    for (statement, span) in block.span_into_iter() {
        let statement = match statement {
            Statement::If {
                condition,
                accept,
                reject,
            } => match values[condition.index()] {
                Some(Value::Bool(taken)) => {
                    *changed = true;
                    let kept = fold_block(
                        expressions,
                        if taken { accept } else { reject },
                        values,
                        changed,
                    );
                    if kept.is_empty() {
                        continue;
                    }
                    Statement::Block(kept)
                }
                _ => {
                    let accept = fold_block(expressions, accept, values, changed);
                    let reject = fold_block(expressions, reject, values, changed);
                    if let Some(store) =
                        collapse_branch_store(expressions, values, condition, &accept, &reject)
                    {
                        *changed = true;
                        store
                    } else {
                        Statement::If {
                            condition,
                            accept,
                            reject,
                        }
                    }
                }
            },
            Statement::Block(inner) => {
                Statement::Block(fold_block(expressions, inner, values, changed))
            }
            Statement::Loop {
                body,
                continuing,
                break_if,
            } => Statement::Loop {
                body: fold_block(expressions, body, values, changed),
                continuing: fold_block(expressions, continuing, values, changed),
                break_if,
            },
            Statement::Switch { selector, cases } => Statement::Switch {
                selector,
                cases: cases
                    .into_iter()
                    .map(|case| naga::SwitchCase {
                        body: fold_block(expressions, case.body, values, changed),
                        ..case
                    })
                    .collect(),
            },
            other => other,
        };
        let leaves = ends(&statement);
        folded.push(statement, span);
        if leaves {
            break;
        }
    }
    folded
}

/// Marks the expressions `block` still evaluates: its emitted ranges and the
/// results its statements produce.
fn mark_evaluated(block: &Block, evaluated: &mut [bool]) {
    for statement in block {
        match statement {
            Statement::Emit(range) => range
                .clone()
                .for_each(|handle| evaluated[handle.index()] = true),
            Statement::Block(inner) => mark_evaluated(inner, evaluated),
            Statement::If { accept, reject, .. } => {
                mark_evaluated(accept, evaluated);
                mark_evaluated(reject, evaluated);
            }
            Statement::Loop {
                body, continuing, ..
            } => {
                mark_evaluated(body, evaluated);
                mark_evaluated(continuing, evaluated);
            }
            Statement::Switch { cases, .. } => cases
                .iter()
                .for_each(|case| mark_evaluated(&case.body, evaluated)),
            Statement::Call {
                result: Some(result),
                ..
            }
            | Statement::Atomic {
                result: Some(result),
                ..
            }
            | Statement::WorkGroupUniformLoad { result, .. } => evaluated[result.index()] = true,
            _ => {}
        }
    }
}

/// Whether `expression` exists only where a statement evaluates it.
fn evaluated_in_place(expression: &Expression) -> bool {
    !matches!(
        expression,
        Expression::Literal(_)
            | Expression::Constant(_)
            | Expression::Override(_)
            | Expression::ZeroValue(_)
            | Expression::FunctionArgument(_)
            | Expression::GlobalVariable(_)
            | Expression::LocalVariable(_)
    )
}

fn fold_function(module: &Module, callees: &naga::Arena<Function>, function: &mut Function) {
    // Run up to 3 rounds so branches pruned in round 1 expose single-store
    // locals (for example short-circuit `&&`/`||` temporaries) in round 2.
    for _ in 0..3 {
        let values = decided_with_callees(module, callees, function, &[], 4);
        let body = std::mem::take(&mut function.body);
        let mut changed = false;
        function.body = fold_block(&function.expressions, body, &values, &mut changed);
        if !changed {
            break;
        }
    }
    let mut evaluated = vec![false; function.expressions.len()];
    mark_evaluated(&function.body, &mut evaluated);
    // A name of an expression no branch left evaluates names nothing.
    let expressions = &function.expressions;
    function.named_expressions.retain(|handle, _| {
        evaluated[handle.index()] || !evaluated_in_place(&expressions[*handle])
    });
}

/// Folds `module`, whose overrides are constants already. Compaction then
/// drops what no entry point reaches any more.
pub fn fold(module: &mut Module) {
    // Snapshot the functions so pure single-return callees remain readable
    // while each function's body is folded in place.
    let callees = module.functions.clone();
    let mut functions = std::mem::take(&mut module.functions);
    for (_, function) in functions.iter_mut() {
        fold_function(module, &callees, function);
    }
    module.functions = functions;
    let mut entry_points = std::mem::take(&mut module.entry_points);
    for entry_point in &mut entry_points {
        fold_function(module, &module.functions, &mut entry_point.function);
    }
    module.entry_points = entry_points;
}
