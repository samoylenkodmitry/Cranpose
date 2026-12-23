use naga::BinaryOperator;

use crate::{arithmetic::binary, condition::Condition};

// The most values, and the most tests of one condition, that are followed: a
// value past them counts as one that only the run decides.
const MAX_CASES: usize = 8;
const MAX_TESTS: usize = 48;

// What the preprocessor can tell of a value: the integer expressions over the
// macros that it can be, each with the condition under which it is that one.
// Where none of them holds, the run decides it. A bool is 1 or 0.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Partial {
    cases: Vec<(Condition, String)>,
}

impl Partial {
    pub(crate) fn known(value: String) -> Self {
        Self::of([(Condition::ALWAYS, value)])
    }

    pub(crate) fn unknown() -> Self {
        Self::default()
    }

    // The bool that is `condition`.
    pub(crate) fn decided(condition: Condition) -> Self {
        let inverse = condition.inverse();
        Self::bool(condition, inverse)
    }

    fn bool(holds: Condition, fails: Condition) -> Self {
        Self::of([(holds, "1".to_string()), (fails, "0".to_string())])
    }

    fn of(cases: impl IntoIterator<Item = (Condition, String)>) -> Self {
        let mut merged: Vec<(Condition, String)> = Vec::new();
        for (condition, value) in cases {
            match merged.iter_mut().find(|(_, known)| *known == value) {
                Some((known, _)) => *known = Condition::any([known.clone(), condition]),
                None => merged.push((condition, value)),
            }
        }
        merged.retain(|(condition, _)| !condition.is_never() && condition.tests() <= MAX_TESTS);
        if merged.len() > MAX_CASES {
            merged.clear();
        }
        Self { cases: merged }
    }

    // Where the bool is known and true.
    pub(crate) fn holds(&self) -> Condition {
        self.when("1")
    }

    // Where the bool is known and false.
    pub(crate) fn fails(&self) -> Condition {
        self.when("0")
    }

    fn when(&self, value: &str) -> Condition {
        self.cases
            .iter()
            .find(|(_, known)| known == value)
            .map_or(Condition::NEVER, |(condition, _)| condition.clone())
    }

    pub(crate) fn inverse(&self) -> Self {
        Self::bool(self.fails(), self.holds())
    }

    // `self` with each value written by `write`.
    pub(crate) fn map(&self, write: impl Fn(&str) -> String) -> Self {
        let cases = self.cases.iter();
        Self::of(cases.map(|(condition, value)| (condition.clone(), write(value))))
    }

    // `self`, known only where it is not negative.
    pub(crate) fn where_not_negative(&self) -> Self {
        Self::of(self.cases.iter().filter_map(|(condition, value)| {
            let whole = Condition::compare(BinaryOperator::GreaterEqual, value, "0")?;
            Some((Condition::all([condition.clone(), whole]), value.clone()))
        }))
    }

    // The bool that `test` makes of the number.
    pub(crate) fn test(&self, test: impl Fn(&str) -> Option<Condition>) -> Self {
        let mut cases = Vec::with_capacity(self.cases.len() * 2);
        for (condition, value) in &self.cases {
            let Some(holds) = test(value) else {
                return Self::unknown();
            };
            let fails = holds.inverse();
            cases.push((Condition::all([condition.clone(), holds]), "1".to_string()));
            cases.push((Condition::all([condition.clone(), fails]), "0".to_string()));
        }
        Self::of(cases)
    }

    // The number compared with `limit`, which is not whole and which the
    // preprocessor cannot read.
    pub(crate) fn against(&self, op: BinaryOperator, limit: f64) -> Self {
        self.test(|value| match op {
            BinaryOperator::Equal => Some(Condition::NEVER),
            BinaryOperator::NotEqual => Some(Condition::ALWAYS),
            BinaryOperator::Less | BinaryOperator::LessEqual => {
                Condition::compare(BinaryOperator::Less, value, &format!("{:.0}", limit.ceil()))
            }
            BinaryOperator::Greater | BinaryOperator::GreaterEqual => Condition::compare(
                BinaryOperator::Greater,
                value,
                &format!("{:.0}", limit.floor()),
            ),
            _ => None,
        })
    }

    fn pairs<'a>(&'a self, other: &'a Self) -> impl Iterator<Item = (Condition, &'a str, &'a str)> {
        self.cases.iter().flat_map(move |(condition, value)| {
            other
                .cases
                .iter()
                .map(move |(other_condition, other_value)| {
                    (
                        Condition::all([condition.clone(), other_condition.clone()]),
                        value.as_str(),
                        other_value.as_str(),
                    )
                })
        })
    }

    // `self op other` for two bools: decided as soon as one side decides it.
    pub(crate) fn logic(&self, op: BinaryOperator, other: &Self) -> Self {
        match op {
            BinaryOperator::And | BinaryOperator::LogicalAnd => Self::bool(
                Condition::all([self.holds(), other.holds()]),
                Condition::any([self.fails(), other.fails()]),
            ),
            BinaryOperator::InclusiveOr | BinaryOperator::LogicalOr => Self::bool(
                Condition::any([self.holds(), other.holds()]),
                Condition::all([self.fails(), other.fails()]),
            ),
            BinaryOperator::ExclusiveOr => self.arithmetic(BinaryOperator::NotEqual, other),
            _ => self.arithmetic(op, other),
        }
    }

    // `self op other` for two numbers. The preprocessor's division would fail
    // on a divisor of zero the run never meets.
    pub(crate) fn arithmetic(&self, op: BinaryOperator, other: &Self) -> Self {
        let mut cases = Vec::new();
        for (condition, left, right) in self.pairs(other) {
            if let Some(holds) = Condition::compare(op, left, right) {
                let fails = holds.inverse();
                cases.push((Condition::all([condition.clone(), holds]), "1".to_string()));
                cases.push((Condition::all([condition, fails]), "0".to_string()));
            } else if let Some(value) = binary(op, left, right) {
                cases.push((condition, value));
            } else {
                return Self::unknown();
            }
        }
        Self::of(cases)
    }

    pub(crate) fn max(&self, other: &Self) -> Self {
        self.pick(BinaryOperator::GreaterEqual, other)
    }

    pub(crate) fn min(&self, other: &Self) -> Self {
        self.pick(BinaryOperator::Less, other)
    }

    // `self` where `self op other` holds, `other` elsewhere.
    fn pick(&self, op: BinaryOperator, other: &Self) -> Self {
        let mut cases = Vec::new();
        for (condition, first, second) in self.pairs(other) {
            let Some(picks) = Condition::compare(op, first, second) else {
                return Self::unknown();
            };
            let leaves = picks.inverse();
            cases.push((
                Condition::all([condition.clone(), picks]),
                first.to_string(),
            ));
            cases.push((Condition::all([condition, leaves]), second.to_string()));
        }
        Self::of(cases)
    }

    // `accept` where the bool is true and `reject` where it is false. Where
    // only the run decides it, a value both sides have is still known.
    pub(crate) fn select(&self, accept: &Self, reject: &Self) -> Self {
        let (holds, fails) = (self.holds(), self.fails());
        let under = |when: &Condition, side: &Self| -> Vec<(Condition, String)> {
            let cases = side.cases.iter();
            cases
                .map(|(condition, value)| {
                    (
                        Condition::all([when.clone(), condition.clone()]),
                        value.clone(),
                    )
                })
                .collect()
        };
        let mut cases = under(&holds, accept);
        cases.extend(under(&fails, reject));
        if !Condition::any([holds, fails]).is_always() {
            let alike = accept
                .pairs(reject)
                .filter(|(_, first, second)| first == second);
            cases.extend(alike.map(|(condition, value, _)| (condition, value.to_string())));
        }
        Self::of(cases)
    }
}
