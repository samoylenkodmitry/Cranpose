// What the preprocessor can tell of a function's expressions, worked out
// statement by statement: a local holds what the statements before left in it,
// and a call returns what its arguments make of its function.
//
// The preprocessor reads integers alone, so a float counts where it is whole,
// as a flag of 0.0 or 1.0 and the number of a mode are. It decides then what
// `cranpose_shader_passes::fold` decides once the constants are known.

use naga::{
    BinaryOperator, Block, Expression, Function, Handle, Literal, LocalVariable, MathFunction,
    Module, ScalarKind, Statement, SwitchCase, TypeInner, valid,
};

use crate::{
    analysis::{Analysis, literal_text},
    arithmetic::unary,
    condition::Condition,
    partial::Partial,
};

// A float up to this one has every whole number before it.
const WHOLE_LIMIT: f64 = 16_777_216.0;

// How a block leaves the statements after it. A `discard` leaves none: the
// fragment runs on as a helper of its neighbours.
enum Exit {
    Falls,
    // By a `break` or a `continue`.
    Leaves,
    Returns(Partial),
    // Some of its paths return and the others do not.
    Mixed,
}

// What a side of an `if` returned, and the condition of that side.
struct EarlyReturn {
    when: Partial,
    value: Partial,
}

// The module before the transform, with the types of its expressions.
pub(crate) struct Validated<'m> {
    pub(crate) module: &'m Module,
    pub(crate) info: &'m valid::ModuleInfo,
}

impl<'m> Validated<'m> {
    // The module's function bodies, functions first, then the entry points.
    pub(crate) fn bodies(&self) -> impl Iterator<Item = (&'m Function, &'m valid::FunctionInfo)> {
        let (module, info) = (self.module, self.info);
        let functions = module
            .functions
            .iter()
            .map(|(handle, function)| (function, &info[handle]));
        let entries = module
            .entry_points
            .iter()
            .enumerate()
            .map(|(index, entry)| (&entry.function, info.get_entry_point(index)));
        functions.chain(entries)
    }
}

pub(crate) struct Evaluation<'a> {
    shader: &'a Validated<'a>,
    function: &'a Function,
    info: &'a valid::FunctionInfo,
    partials: Vec<Partial>,
    locals: Vec<Partial>,
}

impl<'a> Evaluation<'a> {
    // What the preprocessor can tell of each expression of `function`, and of
    // the value it returns, when it is called with `arguments`.
    pub(crate) fn run(
        shader: &'a Validated<'a>,
        (function, info): (&'a Function, &'a valid::FunctionInfo),
        arguments: &[Partial],
    ) -> (Vec<Partial>, Partial) {
        let mut evaluation = Self {
            shader,
            function,
            info,
            partials: vec![Partial::unknown(); function.expressions.len()],
            locals: Vec::with_capacity(function.local_variables.len()),
        };
        for (handle, expression) in function.expressions.iter() {
            evaluation.partials[handle.index()] = match *expression {
                Expression::Literal(literal) => whole(literal),
                Expression::Constant(constant) => evaluation.constant(constant),
                Expression::Override(_) => evaluation.pipeline_constant(handle),
                Expression::FunctionArgument(index) => arguments
                    .get(index as usize)
                    .cloned()
                    .unwrap_or_else(Partial::unknown),
                _ => continue,
            };
        }
        for (_, local) in function.local_variables.iter() {
            let initial = match local.init {
                Some(init) => evaluation.partials[init.index()].clone(),
                None => match shader.module.types[local.ty].inner {
                    TypeInner::Scalar(_) => Partial::known("0".to_string()),
                    _ => Partial::unknown(),
                },
            };
            evaluation.locals.push(initial);
        }
        let returned = match evaluation.block(&function.body) {
            Exit::Returns(value) => value,
            _ => Partial::unknown(),
        };
        (evaluation.partials, returned)
    }

    fn constant(&self, constant: Handle<naga::Constant>) -> Partial {
        let module = self.shader.module;
        match module.global_expressions[module.constants[constant].init] {
            Expression::Literal(literal) => whole(literal),
            _ => Partial::unknown(),
        }
    }

    fn pipeline_constant(&self, expression: Handle<Expression>) -> Partial {
        if self.is(expression, ScalarKind::Float) {
            return Partial::unknown();
        }
        let analysis = Analysis {
            module: self.shader.module,
        };
        match analysis.text(&self.function.expressions, expression) {
            Some(text) if self.is(expression, ScalarKind::Bool) => {
                Partial::decided(Condition::flag(&text))
            }
            Some(text) => Partial::known(text),
            None => Partial::unknown(),
        }
    }

    fn is(&self, expression: Handle<Expression>, kind: ScalarKind) -> bool {
        self.info[expression]
            .ty
            .inner_with(&self.shader.module.types)
            .scalar_kind()
            == Some(kind)
    }

    fn block(&mut self, block: &Block) -> Exit {
        let mut returned: Vec<EarlyReturn> = Vec::new();
        let mut mixed = false;
        for statement in block {
            match self.statement(statement, &mut returned) {
                Exit::Falls => {}
                Exit::Mixed => mixed = true,
                Exit::Leaves if returned.is_empty() && !mixed => return Exit::Leaves,
                Exit::Leaves => return Exit::Mixed,
                Exit::Returns(_) if mixed => return Exit::Returns(Partial::unknown()),
                Exit::Returns(last) => {
                    let value = returned
                        .iter()
                        .rev()
                        .fold(last, |value, early| early.when.select(&early.value, &value));
                    return Exit::Returns(value);
                }
            }
        }
        if mixed || !returned.is_empty() {
            Exit::Mixed
        } else {
            Exit::Falls
        }
    }

    fn statement(&mut self, statement: &Statement, returned: &mut Vec<EarlyReturn>) -> Exit {
        match *statement {
            Statement::Emit(ref range) => {
                for expression in range.clone() {
                    self.partials[expression.index()] = self.expression(expression);
                }
            }
            Statement::Store { pointer, value } => match self.function.expressions[pointer] {
                Expression::LocalVariable(local) => {
                    self.locals[local.index()] = self.partials[value.index()].clone();
                }
                _ => self.forget(pointer),
            },
            Statement::Call {
                function,
                ref arguments,
                result,
            } => {
                if let Some(result) = result {
                    self.partials[result.index()] = self.call(function, arguments);
                }
                for &argument in arguments {
                    self.forget(argument);
                }
            }
            Statement::If {
                condition,
                ref accept,
                ref reject,
            } => return self.branch(condition, (accept, reject), returned),
            Statement::Block(ref inner) => return self.block(inner),
            Statement::Loop {
                ref body,
                ref continuing,
                ..
            } => return self.repeated([body, continuing]),
            Statement::Switch { ref cases, .. } => return self.cases(cases),
            Statement::Return { value } => {
                let value = value.map(|value| self.partials[value.index()].clone());
                return Exit::Returns(value.unwrap_or_default());
            }
            Statement::Break | Statement::Continue => return Exit::Leaves,
            _ => {}
        }
        Exit::Falls
    }

    fn branch(
        &mut self,
        condition: Handle<Expression>,
        (accept, reject): (&Block, &Block),
        returned: &mut Vec<EarlyReturn>,
    ) -> Exit {
        let condition = self.partials[condition.index()].clone();
        let before = self.locals.clone();
        let accepted = self.block(accept);
        let after_accept = std::mem::replace(&mut self.locals, before);
        let rejected = self.block(reject);
        self.join(&condition, (&accepted, after_accept), &rejected);
        match (accepted, rejected) {
            (Exit::Mixed, _) | (_, Exit::Mixed) => return Exit::Mixed,
            (Exit::Returns(accept), Exit::Returns(reject)) => {
                return Exit::Returns(condition.select(&accept, &reject));
            }
            (Exit::Returns(value), _) => returned.push(EarlyReturn {
                when: condition,
                value,
            }),
            (_, Exit::Returns(value)) => returned.push(EarlyReturn {
                when: condition.inverse(),
                value,
            }),
            (Exit::Leaves, Exit::Leaves) => return Exit::Leaves,
            _ => {}
        }
        Exit::Falls
    }

    // A loop's body and what it does between two runs. Each run meets what
    // the run before stored.
    fn repeated(&mut self, blocks: [&Block; 2]) -> Exit {
        for block in blocks {
            self.forget_stores(block);
        }
        let exits = blocks.map(|block| self.block(block));
        for block in blocks {
            self.forget_stores(block);
        }
        falls_unless_returning(&exits)
    }

    fn cases(&mut self, cases: &[SwitchCase]) -> Exit {
        for case in cases {
            self.forget_stores(&case.body);
        }
        let before = self.locals.clone();
        let mut exits = Vec::with_capacity(cases.len());
        for case in cases {
            exits.push(self.block(&case.body));
            self.locals.clone_from(&before);
        }
        falls_unless_returning(&exits)
    }

    // The locals after an `if`: those of the side that goes on, or of the one
    // that `condition` picks. `self.locals` holds the ones after its `else`.
    fn join(
        &mut self,
        condition: &Partial,
        (accepted, after_accept): (&Exit, Vec<Partial>),
        rejected: &Exit,
    ) {
        let goes_on = |exit: &Exit| matches!(exit, Exit::Falls | Exit::Mixed);
        if !goes_on(rejected) {
            self.locals = after_accept;
        } else if goes_on(accepted) {
            for (index, accept) in after_accept.into_iter().enumerate() {
                if accept != self.locals[index] {
                    self.locals[index] = condition.select(&accept, &self.locals[index]);
                }
            }
        }
    }

    // The local variable that `pointer` points into holds something unknown.
    fn forget(&mut self, pointer: Handle<Expression>) {
        if let Some(local) = self.pointed_local(pointer) {
            self.locals[local.index()] = Partial::unknown();
        }
    }

    fn pointed_local(&self, pointer: Handle<Expression>) -> Option<Handle<LocalVariable>> {
        match self.function.expressions[pointer] {
            Expression::LocalVariable(local) => Some(local),
            Expression::Access { base, .. } | Expression::AccessIndex { base, .. } => {
                self.pointed_local(base)
            }
            _ => None,
        }
    }

    fn forget_stores(&mut self, block: &Block) {
        for statement in block {
            match *statement {
                Statement::Store { pointer, .. } => self.forget(pointer),
                Statement::Call { ref arguments, .. } => {
                    for &argument in arguments {
                        self.forget(argument);
                    }
                }
                Statement::Block(ref inner) => self.forget_stores(inner),
                Statement::If {
                    ref accept,
                    ref reject,
                    ..
                } => {
                    self.forget_stores(accept);
                    self.forget_stores(reject);
                }
                Statement::Loop {
                    ref body,
                    ref continuing,
                    ..
                } => {
                    self.forget_stores(body);
                    self.forget_stores(continuing);
                }
                Statement::Switch { ref cases, .. } => {
                    for case in cases {
                        self.forget_stores(&case.body);
                    }
                }
                _ => {}
            }
        }
    }

    fn call(&self, callee: Handle<Function>, arguments: &[Handle<Expression>]) -> Partial {
        let function = &self.shader.module.functions[callee];
        let scalar = function.result.as_ref().is_some_and(|result| {
            matches!(
                self.shader.module.types[result.ty].inner,
                TypeInner::Scalar(_)
            )
        });
        if !scalar {
            return Partial::unknown();
        }
        let arguments: Vec<Partial> = arguments
            .iter()
            .map(|argument| self.partials[argument.index()].clone())
            .collect();
        let info = &self.shader.info[callee];
        Evaluation::run(self.shader, (function, info), &arguments).1
    }

    fn expression(&self, expression: Handle<Expression>) -> Partial {
        let operand = |handle: Handle<Expression>| &self.partials[handle.index()];
        match self.function.expressions[expression] {
            Expression::Load { pointer } => match self.function.expressions[pointer] {
                Expression::LocalVariable(local) => self.locals[local.index()].clone(),
                _ => Partial::unknown(),
            },
            Expression::Unary { expr, .. } if self.is(expr, ScalarKind::Bool) => {
                operand(expr).inverse()
            }
            Expression::Unary { op, expr } if !self.is(expr, ScalarKind::Uint) => {
                operand(expr).map(|value| unary(op, value))
            }
            Expression::Binary { op, left, right } => self.binary(op, left, right),
            Expression::Select {
                condition,
                accept,
                reject,
            } => operand(condition).select(operand(accept), operand(reject)),
            Expression::As { expr, .. } | Expression::Bitcast { expr, .. } => {
                self.cast(expression, expr)
            }
            Expression::Math {
                fun: MathFunction::Max,
                arg,
                arg1: Some(other),
                ..
            } => operand(arg).max(operand(other)),
            Expression::Math {
                fun: MathFunction::Min,
                arg,
                arg1: Some(other),
                ..
            } => operand(arg).min(operand(other)),
            Expression::Math {
                fun: MathFunction::Clamp,
                arg,
                arg1: Some(low),
                arg2: Some(high),
                ..
            } => operand(arg).max(operand(low)).min(operand(high)),
            _ => Partial::unknown(),
        }
    }

    fn cast(&self, expression: Handle<Expression>, from: Handle<Expression>) -> Partial {
        let value = &self.partials[from.index()];
        let bits = matches!(
            self.function.expressions[expression],
            Expression::Bitcast { .. }
        );
        if self.is(expression, ScalarKind::Bool) {
            return value.test(|value| Condition::compare(BinaryOperator::NotEqual, value, "0"));
        }
        // A float's bits are no number, and a negative number has no `u32`.
        if bits && (self.is(expression, ScalarKind::Float) || self.is(from, ScalarKind::Float)) {
            return Partial::unknown();
        }
        if self.is(expression, ScalarKind::Uint) && !self.is(from, ScalarKind::Uint) {
            return value.where_not_negative();
        }
        value.clone()
    }

    fn binary(
        &self,
        op: BinaryOperator,
        left: Handle<Expression>,
        right: Handle<Expression>,
    ) -> Partial {
        let (first, second) = (&self.partials[left.index()], &self.partials[right.index()]);
        if self.is(left, ScalarKind::Float) {
            if let Some(limit) = self.fraction(right) {
                return first.against(op, limit);
            }
            if let Some(limit) = self.fraction(left) {
                return second.against(mirrored(op), limit);
            }
            // Floats round where the preprocessor's integers do not.
            if mirrored(op) == op && !matches!(op, BinaryOperator::Equal | BinaryOperator::NotEqual)
            {
                return Partial::unknown();
            }
        }
        // Below zero a `u32` wraps.
        if op == BinaryOperator::Subtract && self.is(left, ScalarKind::Uint) {
            return Partial::unknown();
        }
        if self.is(left, ScalarKind::Bool) {
            first.logic(op, second)
        } else {
            first.arithmetic(op, second)
        }
    }

    // The float literal or constant `expression`, where it is not whole.
    fn fraction(&self, expression: Handle<Expression>) -> Option<f64> {
        let module = self.shader.module;
        let literal = match self.function.expressions[expression] {
            Expression::Literal(literal) => literal,
            Expression::Constant(constant) => {
                match module.global_expressions[module.constants[constant].init] {
                    Expression::Literal(literal) => literal,
                    _ => return None,
                }
            }
            _ => return None,
        };
        float(literal).filter(|value| value.is_finite() && value.fract() != 0.0)
    }
}

fn falls_unless_returning(exits: &[Exit]) -> Exit {
    if exits
        .iter()
        .any(|exit| matches!(exit, Exit::Returns(_) | Exit::Mixed))
    {
        Exit::Mixed
    } else {
        Exit::Falls
    }
}

// The comparison with its sides exchanged; any other operator as it is.
fn mirrored(op: BinaryOperator) -> BinaryOperator {
    match op {
        BinaryOperator::Less => BinaryOperator::Greater,
        BinaryOperator::LessEqual => BinaryOperator::GreaterEqual,
        BinaryOperator::Greater => BinaryOperator::Less,
        BinaryOperator::GreaterEqual => BinaryOperator::LessEqual,
        other => other,
    }
}

fn float(literal: Literal) -> Option<f64> {
    match literal {
        Literal::F32(value) => Some(f64::from(value)),
        Literal::AbstractFloat(value) => Some(value),
        _ => None,
    }
}

// A literal as the preprocessor reads it.
fn whole(literal: Literal) -> Partial {
    let text = match float(literal) {
        Some(value) if value.fract() == 0.0 && value.abs() <= WHOLE_LIMIT => {
            Some(format!("{value:.0}"))
        }
        Some(_) => None,
        None => literal_text(literal),
    };
    text.map_or_else(Partial::unknown, Partial::known)
}
