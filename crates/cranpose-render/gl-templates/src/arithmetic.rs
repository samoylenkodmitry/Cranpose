// The integer expressions over the macros as text, worked out where their
// operands are numbers.

use naga::{BinaryOperator, UnaryOperator};

// `left op right`, or none where the preprocessor has no such operator or
// could divide by zero.
pub(crate) fn binary(op: BinaryOperator, left: &str, right: &str) -> Option<String> {
    let symbol = symbol(op)?;
    if let (Ok(a), Ok(b)) = (left.parse::<i64>(), right.parse::<i64>())
        && let Some(value) = fold(op, a, b)
    {
        return Some(value.to_string());
    }
    match (op, left, right) {
        (BinaryOperator::Divide | BinaryOperator::Modulo, _, _) => None,
        (BinaryOperator::Multiply | BinaryOperator::And, "0", _)
        | (BinaryOperator::Multiply | BinaryOperator::And, _, "0") => Some("0".to_string()),
        (BinaryOperator::Multiply, "1", other) | (BinaryOperator::Multiply, other, "1") => {
            Some(other.to_string())
        }
        _ => Some(format!("({left} {symbol} {right})")),
    }
}

fn fold(op: BinaryOperator, a: i64, b: i64) -> Option<i64> {
    match op {
        BinaryOperator::Add => a.checked_add(b),
        BinaryOperator::Subtract => a.checked_sub(b),
        BinaryOperator::Multiply => a.checked_mul(b),
        BinaryOperator::And => Some(a & b),
        BinaryOperator::InclusiveOr => Some(a | b),
        BinaryOperator::ExclusiveOr => Some(a ^ b),
        BinaryOperator::ShiftLeft => u32::try_from(b).ok().and_then(|b| a.checked_shl(b)),
        BinaryOperator::ShiftRight => u32::try_from(b).ok().and_then(|b| a.checked_shr(b)),
        _ => None,
    }
}

// `op` applied to the number `operand`, in GLSL and its preprocessor alike.
pub(crate) fn unary(op: UnaryOperator, operand: &str) -> String {
    match (op, operand.parse::<i64>()) {
        (UnaryOperator::Negate, Ok(value)) => value.wrapping_neg().to_string(),
        (UnaryOperator::Negate, Err(_)) => format!("(-{operand})"),
        (UnaryOperator::BitwiseNot, _) => format!("(~{operand})"),
        (UnaryOperator::LogicalNot, _) => format!("(!{operand})"),
    }
}

// How GLSL and its preprocessor write the operators on integers.
pub(crate) fn symbol(op: BinaryOperator) -> Option<&'static str> {
    Some(match op {
        BinaryOperator::Add => "+",
        BinaryOperator::Subtract => "-",
        BinaryOperator::Multiply => "*",
        BinaryOperator::Divide => "/",
        BinaryOperator::Modulo => "%",
        BinaryOperator::Equal => "==",
        BinaryOperator::NotEqual => "!=",
        BinaryOperator::Less => "<",
        BinaryOperator::LessEqual => "<=",
        BinaryOperator::Greater => ">",
        BinaryOperator::GreaterEqual => ">=",
        BinaryOperator::And => "&",
        BinaryOperator::ExclusiveOr => "^",
        BinaryOperator::InclusiveOr => "|",
        BinaryOperator::LogicalAnd => "&&",
        BinaryOperator::LogicalOr => "||",
        BinaryOperator::ShiftLeft => "<<",
        BinaryOperator::ShiftRight => ">>",
    })
}
