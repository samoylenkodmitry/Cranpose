// What the preprocessor can tell of the shader's expressions.

use naga::{
    Arena, BinaryOperator, Expression, Function, Handle, Literal, MathFunction, Module, Scalar,
    ScalarKind, Statement, TypeInner, UnaryOperator,
};

use crate::{
    condition::{symbol, unary},
    definitions::Definitions,
    partial::Partial,
};

/// The module before the transform: what the conditions read.
pub(crate) struct Analysis<'m> {
    pub(crate) module: &'m Module,
}

impl Analysis<'_> {
    /// `expression` as a preprocessor expression over the macros, when the
    /// preprocessor can read it: integers and bools, which it reads as 1 or 0.
    pub(crate) fn text(
        &self,
        arena: &Arena<Expression>,
        expression: Handle<Expression>,
    ) -> Option<String> {
        let globals = &self.module.global_expressions;
        Some(match arena[expression] {
            Expression::Literal(literal) => literal_text(literal)?,
            Expression::Constant(constant) => {
                self.text(globals, self.module.constants[constant].init)?
            }
            Expression::Override(constant) => {
                format!("CP_{}", self.module.overrides[constant].name.as_deref()?)
            }
            Expression::Unary { op, expr } => unary(
                self.unary_operator(op, arena, expr),
                &self.text(arena, expr)?,
            ),
            Expression::Binary { op, left, right } => format!(
                "({} {} {})",
                self.text(arena, left)?,
                symbol(self.binary_operator(op, arena, left))?,
                self.text(arena, right)?
            ),
            Expression::As { expr, .. } | Expression::Bitcast { expr, .. }
                if matches!(
                    self.cast_kind(arena, expression),
                    Some(ScalarKind::Sint | ScalarKind::Uint)
                ) =>
            {
                self.text(arena, expr)?
            }
            Expression::As {
                expr,
                target:
                    Scalar {
                        kind: ScalarKind::Bool,
                        ..
                    },
            } => format!("({} != 0)", self.text(arena, expr)?),
            _ => return None,
        })
    }

    /// `expression`, a constants-only value, as GLSL code: what a pipeline
    /// constant's use in the shader becomes. A constant the pipeline sets is
    /// its macro, cast to its type; one the shader derives from others is
    /// its definition, so its macro, an integer for the preprocessor, never
    /// reaches the code.
    fn code(&self, arena: &Arena<Expression>, expression: Handle<Expression>) -> Option<String> {
        let globals = &self.module.global_expressions;
        Some(match arena[expression] {
            Expression::Literal(literal) => literal_code(literal)?,
            Expression::Constant(constant) => {
                self.code(globals, self.module.constants[constant].init)?
            }
            Expression::Override(constant) => self.override_code(constant)?,
            Expression::Unary { op, expr } => unary(
                self.unary_operator(op, arena, expr),
                &self.code(arena, expr)?,
            ),
            Expression::Binary { op, left, right } => format!(
                "({} {} {})",
                self.code(arena, left)?,
                symbol(self.binary_operator(op, arena, left))?,
                self.code(arena, right)?
            ),
            Expression::As { expr, .. } | Expression::Bitcast { expr, .. } => format!(
                "{}({})",
                cast(self.cast_kind(arena, expression)?)?,
                self.code(arena, expr)?
            ),
            _ => return None,
        })
    }

    /// A pipeline constant's use in code: the macro of one the pipeline sets,
    /// cast to its type; the definition of one the shader derives.
    pub(crate) fn override_code(&self, constant: Handle<naga::Override>) -> Option<String> {
        let found = &self.module.overrides[constant];
        let globals = &self.module.global_expressions;
        if let Some(init) = found.init
            && !matches!(globals[init], Expression::Literal(_))
        {
            return self.code(globals, init);
        }
        let TypeInner::Scalar(Scalar { kind, .. }) = self.module.types[found.ty].inner else {
            return None;
        };
        Some(format!("{}(CP_{})", cast(kind)?, found.name.as_deref()?))
    }

    fn cast_kind(
        &self,
        arena: &Arena<Expression>,
        expression: Handle<Expression>,
    ) -> Option<ScalarKind> {
        match arena[expression] {
            Expression::As { target, .. } => Some(target.kind),
            Expression::Bitcast { ty, .. } => match self.module.types[ty].inner {
                TypeInner::Scalar(Scalar { kind, .. }) => Some(kind),
                _ => None,
            },
            _ => None,
        }
    }

    // `op` as GLSL writes it for operands of the kind of `operand`: the
    // bitwise operators take no bools.
    fn binary_operator(
        &self,
        op: BinaryOperator,
        arena: &Arena<Expression>,
        operand: Handle<Expression>,
    ) -> BinaryOperator {
        match op {
            BinaryOperator::And if self.is_bool(arena, operand) => BinaryOperator::LogicalAnd,
            BinaryOperator::InclusiveOr if self.is_bool(arena, operand) => {
                BinaryOperator::LogicalOr
            }
            BinaryOperator::ExclusiveOr if self.is_bool(arena, operand) => BinaryOperator::NotEqual,
            _ => op,
        }
    }

    fn unary_operator(
        &self,
        op: UnaryOperator,
        arena: &Arena<Expression>,
        operand: Handle<Expression>,
    ) -> UnaryOperator {
        match op {
            UnaryOperator::BitwiseNot if self.is_bool(arena, operand) => UnaryOperator::LogicalNot,
            _ => op,
        }
    }

    /// Whether `expression` is a bool, as the global expressions and the
    /// function's own resolve it.
    fn is_bool(&self, arena: &Arena<Expression>, expression: Handle<Expression>) -> bool {
        match arena[expression] {
            Expression::Literal(Literal::Bool(_)) => true,
            Expression::Override(constant) => {
                is_bool_type(self.module, self.module.overrides[constant].ty)
            }
            Expression::Constant(constant) => {
                is_bool_type(self.module, self.module.constants[constant].ty)
            }
            Expression::Unary {
                op: UnaryOperator::LogicalNot,
                ..
            } => true,
            Expression::Unary { expr, .. } => self.is_bool(arena, expr),
            Expression::Binary { op, left, .. } => match op {
                BinaryOperator::Equal
                | BinaryOperator::NotEqual
                | BinaryOperator::Less
                | BinaryOperator::LessEqual
                | BinaryOperator::Greater
                | BinaryOperator::GreaterEqual
                | BinaryOperator::LogicalAnd
                | BinaryOperator::LogicalOr => true,
                _ => self.is_bool(arena, left),
            },
            Expression::As { .. } | Expression::Bitcast { .. } => {
                self.cast_kind(arena, expression) == Some(ScalarKind::Bool)
            }
            _ => false,
        }
    }

    /// The function a call result comes from, when that function's first
    /// statement returns a value: what the call evaluates to.
    fn returned(&self, callee: Handle<Function>) -> Option<(&Function, Handle<Expression>)> {
        let function = &self.module.functions[callee];
        let first = function
            .body
            .iter()
            .find(|statement| !matches!(statement, Statement::Emit(_)))?;
        match *first {
            Statement::Return { value: Some(value) } => Some((function, value)),
            _ => None,
        }
    }

    /// What the preprocessor can tell of `expression`, given what it can
    /// tell of the expressions before it in `function` (`partials`).
    fn partial(
        &self,
        function: &Function,
        expression: Handle<Expression>,
        partials: &[Partial],
        definitions: &mut Definitions,
    ) -> Partial {
        let arena = &function.expressions;
        let operand = |handle: Handle<Expression>| &partials[handle.index()];
        let partial = match arena[expression] {
            Expression::Literal(_) | Expression::Constant(_) | Expression::Override(_) => self
                .text(arena, expression)
                .filter(|_| self.integral(arena, expression))
                .map_or_else(Partial::unknown, Partial::known),
            Expression::Unary { op, expr } => {
                operand(expr).map(|value| unary(self.unary_operator(op, arena, expr), value))
            }
            Expression::Binary { op, left, right } => {
                let typed = if self.is_bool(arena, left) {
                    left
                } else {
                    right
                };
                operand(left).binary(self.binary_operator(op, arena, typed), operand(right))
            }
            Expression::Select {
                condition,
                accept,
                reject,
            } => operand(condition).select(operand(accept), operand(reject)),
            Expression::As { expr, .. } | Expression::Bitcast { expr, .. }
                if matches!(
                    self.cast_kind(arena, expression),
                    Some(ScalarKind::Sint | ScalarKind::Uint)
                ) =>
            {
                operand(expr).clone()
            }
            Expression::As {
                expr,
                target:
                    Scalar {
                        kind: ScalarKind::Bool,
                        ..
                    },
            } => operand(expr).map(|value| format!("({value} != 0)")),
            Expression::Math {
                fun: MathFunction::Max,
                arg,
                arg1: Some(other),
                ..
            } => operand(arg).pick(BinaryOperator::Greater, operand(other)),
            Expression::Math {
                fun: MathFunction::Min,
                arg,
                arg1: Some(other),
                ..
            } => operand(arg).pick(BinaryOperator::Less, operand(other)),
            Expression::CallResult(callee) => match self.returned(callee) {
                Some((callee, value)) => self.partials(callee, definitions)[value.index()].clone(),
                None => Partial::unknown(),
            },
            _ => Partial::unknown(),
        };
        Partial {
            known: definitions.name(partial.known),
            value: definitions.name(partial.value),
        }
    }

    /// Whether the literal, constant or pipeline constant `expression` is a
    /// bool or an integer, which the preprocessor reads.
    fn integral(&self, arena: &Arena<Expression>, expression: Handle<Expression>) -> bool {
        let ty = match arena[expression] {
            Expression::Literal(literal) => return literal_text(literal).is_some(),
            Expression::Constant(constant) => self.module.constants[constant].ty,
            Expression::Override(constant) => self.module.overrides[constant].ty,
            _ => return false,
        };
        matches!(
            self.module.types[ty].inner,
            TypeInner::Scalar(Scalar {
                kind: ScalarKind::Bool | ScalarKind::Sint | ScalarKind::Uint,
                ..
            })
        )
    }

    /// What the preprocessor can tell of each expression of `function`.
    pub(crate) fn partials(
        &self,
        function: &Function,
        definitions: &mut Definitions,
    ) -> Vec<Partial> {
        let mut partials = Vec::with_capacity(function.expressions.len());
        for (handle, _) in function.expressions.iter() {
            let partial = self.partial(function, handle, &partials, definitions);
            partials.push(partial);
        }
        partials
    }
}

fn is_bool_type(module: &Module, ty: Handle<naga::Type>) -> bool {
    matches!(
        module.types[ty].inner,
        TypeInner::Scalar(Scalar {
            kind: ScalarKind::Bool,
            ..
        })
    )
}

fn literal_text(literal: Literal) -> Option<String> {
    Some(match literal {
        Literal::Bool(value) => u8::from(value).to_string(),
        Literal::U32(value) => value.to_string(),
        Literal::I32(value) => value.to_string(),
        Literal::AbstractInt(value) => value.to_string(),
        Literal::U64(value) => value.to_string(),
        Literal::I64(value) => value.to_string(),
        _ => return None,
    })
}

/// A constant literal as GLSL code.
fn literal_code(literal: Literal) -> Option<String> {
    Some(match literal {
        Literal::Bool(value) => value.to_string(),
        Literal::U32(value) => format!("{value}u"),
        Literal::I32(value) => format!("{value}"),
        Literal::F32(value) => format!("{value:?}"),
        _ => return None,
    })
}

/// The GLSL type a value of `kind` is cast to.
fn cast(kind: ScalarKind) -> Option<&'static str> {
    Some(match kind {
        ScalarKind::Bool => "bool",
        ScalarKind::Uint => "uint",
        ScalarKind::Sint => "int",
        ScalarKind::Float => "float",
        _ => return None,
    })
}
