//! An estimate of the work a fragment shader does for one pixel.

use naga::{
    BinaryOperator, Block, Constant, Expression, Function, Handle, Literal, LocalVariable,
    MathFunction, Module, Statement, TypeInner,
};

// The rounds counted for a loop whose module gives no constant bound.
const OPEN_LOOP_ROUNDS: u64 = 32;
// The operations counted for a texture read.
const TEXTURE_READ: u64 = 8;
// The operations counted for a component of a function that no unit of a GPU
// computes in one step.
const SLOW_FUNCTION: u64 = 4;

/// Returns about how many operations the fragment entry point at `fragment`
/// runs for one pixel.
///
/// Each component of an arithmetic result counts as one, a texture read and
/// a function such as `sin` or `pow` as several. A loop with a constant
/// bound counts its body that many times. A loop up to `min(count, 8)` counts
/// it 8 times, and one whose bound the module does not tell 32 times. Of two
/// branches the longer one counts. The estimate tells a shader that needs
/// thousands of operations from one that needs hundreds. It is no measure of
/// time.
pub fn fragment_operations(
    module: &Module,
    info: &naga::valid::ModuleInfo,
    fragment: usize,
) -> u64 {
    // A valid module calls only functions declared before the caller.
    let mut functions: Vec<u64> = Vec::with_capacity(module.functions.len());
    for (handle, function) in module.functions.iter() {
        let count = Counter {
            module,
            function,
            info: &info[handle],
            functions: &functions,
        }
        .block(&function.body, &mut Starts::default());
        functions.push(count);
    }
    let function = &module.entry_points[fragment].function;
    Counter {
        module,
        function,
        info: info.get_entry_point(fragment),
        functions: &functions,
    }
    .block(&function.body, &mut Starts::default())
}

// The constants last stored in local variables on the way to a statement.
// `None` marks a variable whose value the module does not tell there.
#[derive(Clone, Default)]
struct Starts(Vec<(Handle<LocalVariable>, Option<f64>)>);

impl Starts {
    fn set(&mut self, variable: Handle<LocalVariable>, value: Option<f64>) {
        match self.0.iter_mut().find(|(known, _)| *known == variable) {
            Some(entry) => entry.1 = value,
            None => self.0.push((variable, value)),
        }
    }

    fn get(&self, variable: Handle<LocalVariable>) -> Option<Option<f64>> {
        self.0
            .iter()
            .find(|(known, _)| *known == variable)
            .map(|entry| entry.1)
    }
}

// A store of a local variable. Its value is `None` where the store runs in
// some rounds of a loop only, or stands in a function that a call runs.
struct LocalStore {
    variable: Handle<LocalVariable>,
    value: Option<Handle<Expression>>,
}

struct Counter<'a> {
    module: &'a Module,
    function: &'a Function,
    info: &'a naga::valid::FunctionInfo,
    // The operations of the module's functions so far, by their index.
    functions: &'a [u64],
}

impl Counter<'_> {
    fn block(&self, block: &Block, starts: &mut Starts) -> u64 {
        let mut count = 0u64;
        for statement in block {
            count = count.saturating_add(self.statement(statement, starts));
        }
        count
    }

    fn statement(&self, statement: &Statement, starts: &mut Starts) -> u64 {
        match statement {
            Statement::Emit(range) => range
                .clone()
                .map(|expression| self.expression(expression))
                .fold(0, u64::saturating_add),
            Statement::Block(block) => self.block(block, starts),
            Statement::If { accept, reject, .. } => {
                let branches = [accept, reject];
                self.longest(branches.into_iter(), starts)
            }
            Statement::Switch { cases, .. } => {
                self.longest(cases.iter().map(|case| &case.body), starts)
            }
            Statement::Loop {
                body,
                continuing,
                break_if,
            } => {
                let rounds = self.rounds(body, continuing, *break_if, starts);
                self.forget_stored(body, starts);
                self.forget_stored(continuing, starts);
                let round = self
                    .block(body, &mut starts.clone())
                    .saturating_add(self.block(continuing, &mut starts.clone()));
                rounds.saturating_mul(round)
            }
            Statement::Store { pointer, value } => {
                if let Some(variable) = self.local(*pointer) {
                    starts.set(variable, self.constant(*value));
                }
                0
            }
            Statement::Call {
                function,
                arguments,
                ..
            } => {
                for variable in arguments.iter().filter_map(|&taken| self.local(taken)) {
                    starts.set(variable, None);
                }
                self.functions.get(function.index()).copied().unwrap_or(0)
            }
            _ => 0,
        }
    }

    fn longest<'b>(&self, blocks: impl Iterator<Item = &'b Block>, starts: &mut Starts) -> u64 {
        let mut longest = 0;
        let mut after = starts.clone();
        for block in blocks {
            longest = longest.max(self.block(block, &mut starts.clone()));
            self.forget_stored(block, &mut after);
        }
        *starts = after;
        longest
    }

    // Drops what `starts` tells of the variables that `block` stores.
    fn forget_stored(&self, block: &Block, starts: &mut Starts) {
        self.each_store(block, true, &mut |store| starts.set(store.variable, None));
    }

    // Names each store of a local variable in `block`, which runs once in
    // each round where `steady`. A call that takes a variable may store it.
    fn each_store(&self, block: &Block, steady: bool, each: &mut dyn FnMut(LocalStore)) {
        for statement in block {
            match statement {
                Statement::Store { pointer, value } => {
                    if let Some(variable) = self.local(*pointer) {
                        each(LocalStore {
                            variable,
                            value: steady.then_some(*value),
                        });
                    }
                }
                Statement::Call { arguments, .. } => {
                    for variable in arguments.iter().filter_map(|&taken| self.local(taken)) {
                        each(LocalStore {
                            variable,
                            value: None,
                        });
                    }
                }
                Statement::Block(block) => self.each_store(block, steady, each),
                Statement::If { accept, reject, .. } => {
                    self.each_store(accept, false, each);
                    self.each_store(reject, false, each);
                }
                Statement::Switch { cases, .. } => {
                    for case in cases {
                        self.each_store(&case.body, false, each);
                    }
                }
                Statement::Loop {
                    body, continuing, ..
                } => {
                    self.each_store(body, false, each);
                    self.each_store(continuing, false, each);
                }
                _ => {}
            }
        }
    }

    fn expression(&self, expression: Handle<Expression>) -> u64 {
        let each = match &self.function.expressions[expression] {
            Expression::Unary { .. }
            | Expression::Binary { .. }
            | Expression::Select { .. }
            | Expression::Derivative { .. }
            | Expression::Relational { .. }
            | Expression::As { .. } => 1,
            Expression::Math { fun, .. } => math_operations(*fun),
            Expression::ImageSample { .. } | Expression::ImageLoad { .. } => return TEXTURE_READ,
            _ => return 0,
        };
        each * self.components(expression)
    }

    fn components(&self, expression: Handle<Expression>) -> u64 {
        match self.info[expression].ty.inner_with(&self.module.types) {
            TypeInner::Vector { size, .. } => *size as u64,
            TypeInner::Matrix { columns, rows, .. } => *columns as u64 * *rows as u64,
            _ => 1,
        }
    }

    // How often a loop runs its body: the least of the constant bounds that
    // its own exits give, else the count of an open loop.
    fn rounds(
        &self,
        body: &Block,
        continuing: &Block,
        break_if: Option<Handle<Expression>>,
        starts: &Starts,
    ) -> u64 {
        let exits = body.iter().filter_map(|statement| match statement {
            Statement::If {
                condition,
                accept,
                reject,
            } => match (breaks(accept), breaks(reject)) {
                (false, true) => Some((*condition, true)),
                (true, false) => Some((*condition, false)),
                _ => None,
            },
            _ => None,
        });
        exits
            .chain(break_if.map(|condition| (condition, false)))
            .filter_map(|(condition, stays)| {
                self.bounded_rounds(condition, stays, (body, continuing), starts)
            })
            .min()
            .unwrap_or(OPEN_LOOP_ROUNDS)
    }

    // The rounds of a loop that goes on while `condition` equals `stays`,
    // where that compares a counter with a constant and the counter moves by
    // a constant from a constant.
    fn bounded_rounds(
        &self,
        condition: Handle<Expression>,
        stays: bool,
        (body, continuing): (&Block, &Block),
        starts: &Starts,
    ) -> Option<u64> {
        let (counter, op, bound) = self.compared(condition)?;
        let op = if stays { op } else { opposite(op)? };
        let start = match starts.get(counter) {
            Some(start) => start?,
            None => self.constant_start(counter)?,
        };
        let step = self.step(counter, body, continuing)?;
        let bound = self.farthest(bound, step > 0.0)?;
        rounds_over((bound - start) / step, step > 0.0, op)
    }

    // The variable and the bound that `condition` compares, with the variable to
    // the left.
    fn compared(
        &self,
        condition: Handle<Expression>,
    ) -> Option<(Handle<LocalVariable>, BinaryOperator, Handle<Expression>)> {
        let Expression::Binary { op, left, right } = self.function.expressions[condition] else {
            return None;
        };
        match (self.loaded(left), self.loaded(right)) {
            (Some(counter), None) => Some((counter, op, right)),
            (None, Some(counter)) => Some((counter, mirrored(op)?, left)),
            _ => None,
        }
    }

    // The constant that `bound` equals or never passes: from below for a counter
    // that rises, from above for one that falls.
    fn farthest(&self, bound: Handle<Expression>, rises: bool) -> Option<f64> {
        if let Some(constant) = self.constant(bound) {
            return Some(constant);
        }
        let limits = |limit: Handle<Expression>| self.farthest(limit, rises);
        match self.function.expressions[bound] {
            Expression::Math {
                fun: MathFunction::Min,
                arg,
                arg1: Some(other),
                ..
            } if rises => {
                let known = [arg, other].into_iter().filter_map(limits);
                known.reduce(f64::min)
            }
            Expression::Math {
                fun: MathFunction::Max,
                arg,
                arg1: Some(other),
                ..
            } if !rises => {
                let known = [arg, other].into_iter().filter_map(limits);
                known.reduce(f64::max)
            }
            Expression::Math {
                fun: MathFunction::Clamp,
                arg1: Some(least),
                arg2: Some(most),
                ..
            } => limits(if rises { most } else { least }),
            Expression::As { expr, .. } => limits(expr),
            _ => None,
        }
    }

    // By how much a round moves `counter`, where the loop stores it once.
    fn step(
        &self,
        counter: Handle<LocalVariable>,
        body: &Block,
        continuing: &Block,
    ) -> Option<f64> {
        let mut stores = 0;
        let mut stored = None;
        let mut each = |store: LocalStore| {
            if store.variable == counter {
                stores += 1;
                stored = store.value;
            }
        };
        self.each_store(body, true, &mut each);
        self.each_store(continuing, true, &mut each);
        if stores != 1 {
            return None;
        }
        let Expression::Binary { op, left, right } = self.function.expressions[stored?] else {
            return None;
        };
        match op {
            BinaryOperator::Add if self.loaded(left) == Some(counter) => self.constant(right),
            BinaryOperator::Add if self.loaded(right) == Some(counter) => self.constant(left),
            BinaryOperator::Subtract if self.loaded(left) == Some(counter) => {
                self.constant(right).map(|step| -step)
            }
            _ => None,
        }
    }

    fn loaded(&self, expression: Handle<Expression>) -> Option<Handle<LocalVariable>> {
        let Expression::Load { pointer } = self.function.expressions[expression] else {
            return None;
        };
        self.local(pointer)
    }

    fn local(&self, pointer: Handle<Expression>) -> Option<Handle<LocalVariable>> {
        match self.function.expressions[pointer] {
            Expression::LocalVariable(variable) => Some(variable),
            _ => None,
        }
    }

    fn constant_start(&self, variable: Handle<LocalVariable>) -> Option<f64> {
        self.constant(self.function.local_variables[variable].init?)
    }

    fn constant(&self, expression: Handle<Expression>) -> Option<f64> {
        match self.function.expressions[expression] {
            Expression::Literal(literal) => number(literal),
            Expression::Constant(constant) => self.global_constant(constant),
            Expression::Unary {
                op: naga::UnaryOperator::Negate,
                expr,
            } => self.constant(expr).map(|value| -value),
            _ => None,
        }
    }

    fn global_constant(&self, constant: Handle<Constant>) -> Option<f64> {
        match self.module.global_expressions[self.module.constants[constant].init] {
            Expression::Literal(literal) => number(literal),
            _ => None,
        }
    }
}

// The rounds of a counter that crosses `span` steps to its bound while `op`
// holds between the two.
fn rounds_over(span: f64, rises: bool, op: BinaryOperator) -> Option<u64> {
    let rounds = match (op, rises) {
        (BinaryOperator::Less, true) | (BinaryOperator::Greater, false) => span.ceil(),
        (BinaryOperator::LessEqual, true) | (BinaryOperator::GreaterEqual, false) => {
            span.floor() + 1.0
        }
        (BinaryOperator::NotEqual, _) if span >= 0.0 => span.ceil(),
        _ => return None,
    };
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a finite count of rounds from zero up, and the cast saturates"
    )]
    rounds.is_finite().then(|| rounds.max(0.0) as u64)
}

fn breaks(block: &Block) -> bool {
    matches!(&**block, [Statement::Break])
}

fn math_operations(function: MathFunction) -> u64 {
    match function {
        MathFunction::Cos
        | MathFunction::Cosh
        | MathFunction::Sin
        | MathFunction::Sinh
        | MathFunction::Tan
        | MathFunction::Tanh
        | MathFunction::Acos
        | MathFunction::Asin
        | MathFunction::Atan
        | MathFunction::Atan2
        | MathFunction::Asinh
        | MathFunction::Acosh
        | MathFunction::Atanh
        | MathFunction::Exp
        | MathFunction::Exp2
        | MathFunction::Log
        | MathFunction::Log2
        | MathFunction::Pow
        | MathFunction::Sqrt
        | MathFunction::InverseSqrt
        | MathFunction::Length
        | MathFunction::Distance
        | MathFunction::Normalize
        | MathFunction::SmoothStep => SLOW_FUNCTION,
        MathFunction::Dot | MathFunction::Cross | MathFunction::Mix => 2,
        _ => 1,
    }
}

fn number(literal: Literal) -> Option<f64> {
    match literal {
        Literal::F64(value) | Literal::AbstractFloat(value) => Some(value),
        Literal::F32(value) => Some(f64::from(value)),
        Literal::U32(value) => Some(f64::from(value)),
        Literal::I32(value) => Some(f64::from(value)),
        _ => None,
    }
}

// `op` with its two sides exchanged.
fn mirrored(op: BinaryOperator) -> Option<BinaryOperator> {
    match op {
        BinaryOperator::Less => Some(BinaryOperator::Greater),
        BinaryOperator::LessEqual => Some(BinaryOperator::GreaterEqual),
        BinaryOperator::Greater => Some(BinaryOperator::Less),
        BinaryOperator::GreaterEqual => Some(BinaryOperator::LessEqual),
        BinaryOperator::NotEqual | BinaryOperator::Equal => Some(op),
        _ => None,
    }
}

// The comparison that holds where `op` does not.
fn opposite(op: BinaryOperator) -> Option<BinaryOperator> {
    match op {
        BinaryOperator::Less => Some(BinaryOperator::GreaterEqual),
        BinaryOperator::LessEqual => Some(BinaryOperator::Greater),
        BinaryOperator::Greater => Some(BinaryOperator::LessEqual),
        BinaryOperator::GreaterEqual => Some(BinaryOperator::Less),
        BinaryOperator::Equal => Some(BinaryOperator::NotEqual),
        BinaryOperator::NotEqual => Some(BinaryOperator::Equal),
        _ => None,
    }
}
