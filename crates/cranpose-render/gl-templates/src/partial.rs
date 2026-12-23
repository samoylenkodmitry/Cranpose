use naga::BinaryOperator;

use crate::condition::{and, binary, mix, not, or, symbol};

/// What the preprocessor can tell of a value: the condition under which the
/// pipeline constants decide it, and the value then, both integer
/// expressions over the macros. A bool is 1 or 0.
#[derive(Clone, Debug)]
pub(crate) struct Partial {
    pub(crate) known: String,
    pub(crate) value: String,
}

impl Partial {
    pub(crate) fn known(value: String) -> Self {
        Self {
            known: "1".to_string(),
            value,
        }
    }

    pub(crate) fn unknown() -> Self {
        Self {
            known: "0".to_string(),
            value: "0".to_string(),
        }
    }

    /// `self` with its value written by `write`, known where it is.
    pub(crate) fn map(&self, write: impl FnOnce(&str) -> String) -> Self {
        Self {
            known: self.known.clone(),
            value: write(&self.value),
        }
    }

    /// `self op other`. The preprocessor's division would fail on a divisor of
    /// zero the run never meets.
    pub(crate) fn binary(&self, op: BinaryOperator, other: &Self) -> Self {
        match op {
            BinaryOperator::LogicalAnd => self.and(other),
            BinaryOperator::LogicalOr => self.or(other),
            BinaryOperator::Divide | BinaryOperator::Modulo => Self::unknown(),
            _ => match symbol(op) {
                Some(symbol) => Self {
                    known: and(&self.known, &other.known),
                    value: binary(symbol, &self.value, &other.value),
                },
                None => Self::unknown(),
            },
        }
    }

    /// `self` where `self op other` holds, `other` elsewhere.
    pub(crate) fn pick(&self, op: BinaryOperator, other: &Self) -> Self {
        let Some(symbol) = symbol(op) else {
            return Self::unknown();
        };
        let firsts = binary(symbol, &self.value, &other.value);
        Self {
            known: and(&self.known, &other.known),
            value: mix(&firsts, &self.value, &other.value),
        }
    }

    /// The value when it is known and true.
    pub(crate) fn holds(&self) -> String {
        and(&self.known, &self.value)
    }

    /// The value when it is known and false.
    pub(crate) fn fails(&self) -> String {
        and(&self.known, &not(&self.value))
    }

    /// Bool `self & other`: false as soon as either is known false.
    fn and(&self, other: &Self) -> Self {
        Self {
            known: or(
                &and(&self.known, &other.known),
                &or(&self.fails(), &other.fails()),
            ),
            value: and(&self.holds(), &other.holds()),
        }
    }

    /// Bool `self | other`: true as soon as either is known true.
    fn or(&self, other: &Self) -> Self {
        Self {
            known: or(
                &and(&self.known, &other.known),
                &or(&self.holds(), &other.holds()),
            ),
            value: or(&self.holds(), &other.holds()),
        }
    }

    /// `select(reject, accept, self)`: known when the condition is and the
    /// side it picks is.
    pub(crate) fn select(&self, accept: &Self, reject: &Self) -> Self {
        Self {
            known: or(
                &and(&self.holds(), &accept.known),
                &and(&self.fails(), &reject.known),
            ),
            value: mix(&self.value, &accept.value, &reject.value),
        }
    }
}
