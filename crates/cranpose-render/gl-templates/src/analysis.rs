// The shader's constants as the preprocessor reads them and as code.

use naga::{
    Arena, BinaryOperator, Expression, Handle, Literal, Module, Scalar, ScalarKind, TypeInner,
    UnaryOperator,
};

use crate::arithmetic::{symbol, unary};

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

    // `op` as GLSL writes it for operands of the kind of `left`: the bitwise
    // operators take no bools.
    fn binary_operator(
        &self,
        op: BinaryOperator,
        arena: &Arena<Expression>,
        left: Handle<Expression>,
    ) -> BinaryOperator {
        match op {
            BinaryOperator::And if self.is_bool(arena, left) => BinaryOperator::LogicalAnd,
            BinaryOperator::InclusiveOr if self.is_bool(arena, left) => BinaryOperator::LogicalOr,
            BinaryOperator::ExclusiveOr if self.is_bool(arena, left) => BinaryOperator::NotEqual,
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

pub(crate) fn literal_text(literal: Literal) -> Option<String> {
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
