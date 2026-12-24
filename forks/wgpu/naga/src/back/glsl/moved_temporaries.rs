use alloc::vec::Vec;

use crate::{
    arena::HandleSet, back, valid, BinaryOperator, Block, Expression, Function, GlobalVariable,
    Handle, MathFunction, Module, ScalarKind, Statement, TypeInner,
};

/// How deep the text of moved temporaries may nest. A browser refuses a WebGL
/// shader whose expressions nest more than 256 deep.
const MAX_DEPTH: u8 = 64;

/// Collects the temporaries of `function` whose reader takes their expression
/// into `moved`.
///
/// A temporary moves when its reader reads it once and stands in the same block
/// with no statement but an `Emit` between the two, and when the move takes no
/// work past a call or a branch. A driver's compiler gets the same straight code
/// in the same order then, so the cycles and the registers stay. In detail:
///
/// - A call's result moves only when the call stays the first work of the run.
///   A call that writes or discards stays a statement. A struct a call returns
///   stays a temporary, because Arm's compiler takes more registers without it.
/// - A side of `?:`, `&&` and `||` is a branch. Nothing moves into one or past
///   one, and a value that has one moves only when it is all of the operand.
/// - A texture sample and a derivative stay temporaries.
/// - The writer gives every value and texture `highp` in ES, so no move changes
///   a precision. A value with another one must stay a temporary.
pub(super) fn collect(
    (module, info): (&Module, &valid::ModuleInfo),
    (function, function_info): (&Function, &valid::FunctionInfo),
    ty: &back::FunctionType,
    baked: &back::NeedBakeExpressions,
    moved: &mut HandleSet<Expression>,
) {
    moved.clear_for_arena(&function.expressions);
    let mut walk = Walk {
        source: Source {
            module,
            info,
            function,
            function_info,
            is_entry_point: matches!(*ty, back::FunctionType::EntryPoint(_)),
            baked,
        },
        moved,
        open: Vec::new(),
        is_open: HandleSet::for_arena(&function.expressions),
        passed: Work::None,
        deepest: 0,
        call_depth: 0,
    };
    walk.block(&function.body);
}

/// What the text of an expression makes the GPU do.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Work {
    /// It names a value, takes one apart or puts one together.
    None,
    Straight,
    /// An operator may skip a part of it, or this pass does not know it.
    Branch,
}

/// A function to write, and what the writer writes for its expressions.
#[derive(Clone, Copy)]
struct Source<'a> {
    module: &'a Module,
    info: &'a valid::ModuleInfo,
    function: &'a Function,
    function_info: &'a valid::FunctionInfo,
    is_entry_point: bool,
    baked: &'a back::NeedBakeExpressions,
}

impl Source<'_> {
    fn is_temporary(&self, handle: Handle<Expression>) -> bool {
        self.function.named_expressions.contains_key(&handle)
            || self.baked.contains(&handle)
            || matches!(self.function.expressions[handle], Expression::CallResult(_))
    }

    fn type_of(&self, handle: Handle<Expression>) -> &TypeInner {
        self.function_info[handle].ty.inner_with(&self.module.types)
    }

    fn is_vector(&self, handle: Handle<Expression>) -> bool {
        matches!(*self.type_of(handle), TypeInner::Vector { .. })
    }

    fn is_struct(&self, handle: Handle<Expression>) -> bool {
        matches!(*self.type_of(handle), TypeInner::Struct { .. })
    }

    /// The work of `handle` with that of its operands which are no temporaries.
    fn work(&self, handle: Handle<Expression>) -> Work {
        let mut of_operands = Work::None;
        let own = self.operands(handle, &mut |operand| {
            if !self.is_temporary(operand) {
                of_operands = of_operands.max(self.work(operand));
            }
        });
        own.max(of_operands)
    }

    /// Passes the operands the writer writes once for `handle`, and no operator
    /// skips, to `visit`, in the order of the text. Returns the work of `handle`.
    fn operands(
        &self,
        handle: Handle<Expression>,
        visit: &mut dyn FnMut(Handle<Expression>),
    ) -> Work {
        match self.function.expressions[handle] {
            Expression::Literal(_)
            | Expression::Constant(_)
            | Expression::ZeroValue(_)
            | Expression::FunctionArgument(_)
            | Expression::GlobalVariable(_)
            | Expression::LocalVariable(_) => Work::None,
            Expression::CallResult(_) => Work::Straight,
            Expression::Access { base, index } => {
                visit(base);
                visit(index);
                Work::None
            }
            Expression::AccessIndex { base: operand, .. }
            | Expression::Swizzle {
                vector: operand, ..
            }
            | Expression::Splat { value: operand, .. }
            | Expression::Load { pointer: operand } => {
                visit(operand);
                Work::None
            }
            Expression::Compose { ref components, .. } => {
                components.iter().copied().for_each(visit);
                Work::None
            }
            Expression::Unary { expr: operand, .. }
            | Expression::Derivative { expr: operand, .. }
            | Expression::Relational {
                argument: operand, ..
            }
            | Expression::As { expr: operand, .. }
            | Expression::Bitcast { expr: operand, .. }
            | Expression::ImageSample {
                coordinate: operand,
                ..
            } => {
                visit(operand);
                Work::Straight
            }
            Expression::Binary { op, left, right } => {
                let of_bools = self.type_of(left).scalar_kind() == Some(ScalarKind::Bool);
                match op {
                    BinaryOperator::Modulo => Work::Branch,
                    BinaryOperator::And | BinaryOperator::InclusiveOr
                        if of_bools && self.is_vector(left) =>
                    {
                        Work::Branch
                    }
                    BinaryOperator::LogicalAnd | BinaryOperator::LogicalOr => {
                        visit(left);
                        Work::Branch
                    }
                    BinaryOperator::And | BinaryOperator::InclusiveOr if of_bools => {
                        visit(left);
                        Work::Branch
                    }
                    _ => {
                        visit(left);
                        visit(right);
                        Work::Straight
                    }
                }
            }
            Expression::Select { condition, .. } if !self.is_vector(condition) => {
                visit(condition);
                Work::Branch
            }
            Expression::Select {
                condition,
                accept,
                reject,
            } if self.type_of(accept).scalar_kind() == Some(ScalarKind::Float) => {
                visit(reject);
                visit(accept);
                visit(condition);
                Work::Straight
            }
            Expression::Math {
                fun,
                arg,
                arg1,
                arg2,
                arg3,
            } if is_written_as_call(fun)
                && self.type_of(arg).scalar_kind() == Some(ScalarKind::Float) =>
            {
                [Some(arg), arg1, arg2, arg3]
                    .into_iter()
                    .flatten()
                    .for_each(visit);
                Work::Straight
            }
            _ => Work::Branch,
        }
    }

    /// Passes the operands the writer writes once for `statement` to `visit`,
    /// in the order of the text.
    fn statement_operands(&self, statement: &Statement, visit: &mut dyn FnMut(Handle<Expression>)) {
        match *statement {
            Statement::Store { pointer, value } => {
                visit(pointer);
                visit(value);
            }
            Statement::If {
                condition: operand, ..
            }
            | Statement::Switch {
                selector: operand, ..
            } => visit(operand),
            Statement::Call { ref arguments, .. } => arguments.iter().copied().for_each(visit),
            // An entry point writes each member of a struct it returns from a
            // text of its own, unless the struct is a `Compose`.
            Statement::Return { value: Some(value) }
                if !self.is_entry_point
                    || !self.is_struct(value)
                    || matches!(self.function.expressions[value], Expression::Compose { .. }) =>
            {
                visit(value)
            }
            _ => {}
        }
    }

    fn writes_nothing(&self, function: Handle<Function>) -> bool {
        let info = &self.info[function];
        let is_written = |(global, _): (Handle<GlobalVariable>, _)| {
            info[global].contains(valid::GlobalUse::WRITE)
        };
        // A function with a barrier runs in no fragment shader.
        !info.may_kill
            && info
                .available_stages
                .contains(valid::ShaderStages::FRAGMENT)
            && !self.module.global_variables.iter().any(is_written)
            && self.module.functions[function]
                .arguments
                .iter()
                .all(|it| self.module.types[it.ty].inner.pointer_space().is_none())
    }
}

struct Walk<'a> {
    source: Source<'a>,
    moved: &'a mut HandleSet<Expression>,
    /// The temporaries emitted since the last other statement, in order. A
    /// call's result or a value with a branch is the first.
    open: Vec<Handle<Expression>>,
    is_open: HandleSet<Expression>,
    /// The work before the operand the walk is at, in the text of its reader.
    passed: Work,
    /// How deep the text of the statement nests so far.
    deepest: u8,
    /// How deep the text of the call nests whose result is open.
    call_depth: u8,
}

impl Walk<'_> {
    fn block(&mut self, block: &Block) {
        let source = self.source;
        for statement in block.iter() {
            if let Statement::Emit(ref range) = *statement {
                for handle in range.clone().filter(|&it| source.is_temporary(it)) {
                    if source.work(handle) == Work::Branch {
                        self.read_operands_of(handle);
                        self.close();
                    }
                    self.open(handle);
                }
                continue;
            }
            self.passed = Work::None;
            self.deepest = 0;
            source.statement_operands(statement, &mut |operand| self.read(operand, 0));
            let deepest = self.deepest;
            self.close();
            match *statement {
                Statement::Block(ref inner) => self.block(inner),
                Statement::If {
                    ref accept,
                    ref reject,
                    ..
                } => {
                    self.block(accept);
                    self.block(reject);
                }
                Statement::Switch { ref cases, .. } => {
                    cases.iter().for_each(|case| self.block(&case.body));
                }
                Statement::Loop {
                    ref body,
                    ref continuing,
                    ..
                } => {
                    self.block(body);
                    self.block(continuing);
                }
                Statement::Call {
                    function,
                    result: Some(result),
                    ..
                } if source.writes_nothing(function) && !source.is_struct(result) => {
                    self.call_depth = deepest + 1;
                    self.open(result);
                }
                _ => {}
            }
        }
        self.close();
    }

    fn open(&mut self, handle: Handle<Expression>) {
        self.open.push(handle);
        self.is_open.insert(handle);
    }

    /// Leaves the open temporaries no reader took where they are, with the
    /// temporaries each of them reads moved into it.
    fn close(&mut self) {
        while let Some(handle) = self.open.pop() {
            self.is_open.remove(handle);
            if !self.moved.contains(handle) {
                self.read_operands_of(handle);
            }
        }
    }

    fn read_operands_of(&mut self, temporary: Handle<Expression>) {
        self.passed = Work::None;
        self.read_operands(temporary, 0);
    }

    /// Follows `handle`, an operand `depth` deep in the text of a reader, to the
    /// temporaries that move there. The text of an expression with several
    /// readers is written at each of them.
    fn read(&mut self, handle: Handle<Expression>, depth: u8) {
        let source = self.source;
        if source.function_info[handle].ref_count != 1 || depth >= MAX_DEPTH {
            return;
        }
        let mut deepest = depth;
        if source.is_temporary(handle) {
            if !self.moves(handle, depth) {
                return;
            }
            self.moved.insert(handle);
            if let Expression::CallResult(_) = source.function.expressions[handle] {
                deepest += self.call_depth;
            }
        }
        self.deepest = self.deepest.max(deepest);
        self.read_operands(handle, depth);
    }

    fn read_operands(&mut self, handle: Handle<Expression>, depth: u8) {
        let source = self.source;
        let work = source.operands(handle, &mut |operand| self.read(operand, depth + 1));
        self.passed = self.passed.max(work);
    }

    fn moves(&self, handle: Handle<Expression>, depth: u8) -> bool {
        let source = self.source;
        if !self.is_open.contains(handle) {
            return false;
        }
        let stays_first = || {
            self.passed == Work::None
                && self.open.iter().all(|&it| {
                    it == handle || self.moved.contains(it) || source.work(it) == Work::None
                })
        };
        match source.function.expressions[handle] {
            Expression::ImageSample { .. }
            | Expression::ImageLoad { .. }
            | Expression::Derivative { .. } => false,
            Expression::CallResult(_) => depth + self.call_depth < MAX_DEPTH && stays_first(),
            _ if source.work(handle) == Work::Branch => depth == 0 && stays_first(),
            _ => self.passed != Work::Branch,
        }
    }
}

/// Whether the writer writes `fun` of floats as one GLSL call.
const fn is_written_as_call(fun: MathFunction) -> bool {
    use MathFunction as Mf;
    matches!(
        fun,
        Mf::Abs
            | Mf::Min
            | Mf::Max
            | Mf::Clamp
            | Mf::Saturate
            | Mf::Cos
            | Mf::Sin
            | Mf::Tan
            | Mf::Acos
            | Mf::Asin
            | Mf::Atan
            | Mf::Atan2
            | Mf::Radians
            | Mf::Degrees
            | Mf::Ceil
            | Mf::Floor
            | Mf::Round
            | Mf::Fract
            | Mf::Trunc
            | Mf::Exp
            | Mf::Exp2
            | Mf::Log
            | Mf::Log2
            | Mf::Pow
            | Mf::Dot
            | Mf::Outer
            | Mf::Cross
            | Mf::Distance
            | Mf::Length
            | Mf::Normalize
            | Mf::FaceForward
            | Mf::Reflect
            | Mf::Refract
            | Mf::Sign
            | Mf::Fma
            | Mf::Mix
            | Mf::Step
            | Mf::SmoothStep
            | Mf::Sqrt
            | Mf::InverseSqrt
    )
}
