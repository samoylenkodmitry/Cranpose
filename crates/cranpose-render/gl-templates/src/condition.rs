// Preprocessor conditions as text: integer expressions over the macros, a bool
// as 1 or 0, worked out where the operands are known.

use naga::{BinaryOperator, UnaryOperator};

/// `first` where `condition`, a bool, holds, `second` otherwise, without
/// the conditional operator GLSL's preprocessor lacks.
pub(crate) fn mix(condition: &str, first: &str, second: &str) -> String {
    match (condition, first, second) {
        ("1", _, _) => first.to_string(),
        ("0", _, _) => second.to_string(),
        _ if first == second => first.to_string(),
        (_, _, "0") => binary("*", condition, first),
        (_, "0", _) => binary("*", &not(condition), second),
        _ => format!("({condition} * {first} + {} * {second})", not(condition)),
    }
}

/// `left symbol right`, worked out where both are integers.
pub(crate) fn binary(symbol: &str, left: &str, right: &str) -> String {
    if let (Ok(a), Ok(b)) = (left.parse::<i64>(), right.parse::<i64>())
        && let Some(value) = fold(symbol, a, b)
    {
        return value.to_string();
    }
    match (symbol, left, right) {
        ("*" | "&", "0", _) | ("*" | "&", _, "0") => "0".to_string(),
        ("*", "1", other) | ("*", other, "1") => other.to_string(),
        _ => format!("({left} {symbol} {right})"),
    }
}

/// `a symbol b` for two integers, where it has a value.
fn fold(symbol: &str, a: i64, b: i64) -> Option<i64> {
    let compared = match symbol {
        "==" => Some(a == b),
        "!=" => Some(a != b),
        "<" => Some(a < b),
        "<=" => Some(a <= b),
        ">" => Some(a > b),
        ">=" => Some(a >= b),
        _ => None,
    };
    if let Some(compared) = compared {
        return Some(i64::from(compared));
    }
    match symbol {
        "+" => a.checked_add(b),
        "-" => a.checked_sub(b),
        "*" => a.checked_mul(b),
        "&" => Some(a & b),
        "|" => Some(a | b),
        "^" => Some(a ^ b),
        "<<" => u32::try_from(b).ok().and_then(|b| a.checked_shl(b)),
        ">>" => u32::try_from(b).ok().and_then(|b| a.checked_shr(b)),
        _ => None,
    }
}

pub(crate) fn and(left: &str, right: &str) -> String {
    match (left, right) {
        ("0", _) | (_, "0") => "0".to_string(),
        ("1", other) | (other, "1") => other.to_string(),
        _ if left == right => left.to_string(),
        _ => format!("({left} && {right})"),
    }
}

pub(crate) fn or(left: &str, right: &str) -> String {
    match (left, right) {
        ("1", _) | (_, "1") => "1".to_string(),
        ("0", other) | (other, "0") => other.to_string(),
        _ if left == right => left.to_string(),
        _ => format!("({left} || {right})"),
    }
}

pub(crate) fn not(value: &str) -> String {
    match value {
        "1" => "0".to_string(),
        "0" => "1".to_string(),
        _ => match negated(value) {
            Some(inner) => inner.to_string(),
            None => format!("(!{value})"),
        },
    }
}

/// `inner` where `value` is `(!inner)` as a whole.
fn negated(value: &str) -> Option<&str> {
    let inner = value.strip_prefix("(!")?.strip_suffix(')')?;
    let mut depth = 0i32;
    for character in inner.chars() {
        depth += match character {
            '(' => 1,
            ')' => -1,
            _ => 0,
        };
        if depth < 0 {
            return None;
        }
    }
    (depth == 0).then_some(inner)
}

/// `op` applied to `operand`, in GLSL and its preprocessor alike.
pub(crate) fn unary(op: UnaryOperator, operand: &str) -> String {
    match op {
        UnaryOperator::LogicalNot => not(operand),
        UnaryOperator::BitwiseNot => format!("(~{operand})"),
        UnaryOperator::Negate => format!("(-{operand})"),
    }
}

/// How GLSL and its preprocessor write each binary operator.
const SYMBOLS: [(BinaryOperator, &str); 18] = [
    (BinaryOperator::Add, "+"),
    (BinaryOperator::Subtract, "-"),
    (BinaryOperator::Multiply, "*"),
    (BinaryOperator::Divide, "/"),
    (BinaryOperator::Modulo, "%"),
    (BinaryOperator::Equal, "=="),
    (BinaryOperator::NotEqual, "!="),
    (BinaryOperator::Less, "<"),
    (BinaryOperator::LessEqual, "<="),
    (BinaryOperator::Greater, ">"),
    (BinaryOperator::GreaterEqual, ">="),
    (BinaryOperator::And, "&"),
    (BinaryOperator::ExclusiveOr, "^"),
    (BinaryOperator::InclusiveOr, "|"),
    (BinaryOperator::LogicalAnd, "&&"),
    (BinaryOperator::LogicalOr, "||"),
    (BinaryOperator::ShiftLeft, "<<"),
    (BinaryOperator::ShiftRight, ">>"),
];

pub(crate) fn symbol(op: BinaryOperator) -> Option<&'static str> {
    SYMBOLS
        .iter()
        .find(|(candidate, _)| *candidate == op)
        .map(|(_, symbol)| *symbol)
}

/// The longest condition a function is put under; one longer keeps the
/// function in every template.
const MAX_REACH: usize = 2048;

/// "1" if any of `conditions` is, "0" if there are none, their disjunction
/// otherwise.
pub(crate) fn any_of<'s>(conditions: impl Iterator<Item = &'s str>) -> String {
    let mut terms: Vec<&str> = Vec::new();
    for condition in conditions {
        if condition == "1" {
            return "1".to_string();
        }
        if condition != "0" && !terms.contains(&condition) {
            terms.push(condition);
        }
    }
    let text = match terms.as_slice() {
        [] => "0".to_string(),
        [only] => (*only).to_string(),
        _ => format!("({})", terms.join(" || ")),
    };
    if text.len() > MAX_REACH {
        "1".to_string()
    } else {
        text
    }
}

/// "0" if any of `conditions` is, "1" if there are none, their conjunction
/// otherwise.
pub(crate) fn all_of<'s>(conditions: impl Iterator<Item = &'s str>) -> String {
    let mut terms: Vec<&str> = Vec::new();
    for condition in conditions {
        if condition == "0" {
            return "0".to_string();
        }
        if condition != "1" && !terms.contains(&condition) {
            terms.push(condition);
        }
    }
    match terms.as_slice() {
        [] => "1".to_string(),
        [only] => (*only).to_string(),
        _ => format!("({})", terms.join(" && ")),
    }
}
