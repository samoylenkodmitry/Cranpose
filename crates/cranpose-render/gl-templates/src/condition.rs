// The preprocessor conditions of a template: tests on the pipeline constants,
// joined with `all` and `any` and simplified as they are joined.

use naga::BinaryOperator;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Relation {
    Equal,
    NotEqual,
    Less,
    AtLeast,
}

// Two integer expressions over the macros compared, a number on the right.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Test {
    left: String,
    relation: Relation,
    right: String,
}

impl Test {
    fn inverse(&self) -> Self {
        let relation = match self.relation {
            Relation::Equal => Relation::NotEqual,
            Relation::NotEqual => Relation::Equal,
            Relation::Less => Relation::AtLeast,
            Relation::AtLeast => Relation::Less,
        };
        Self {
            relation,
            ..self.clone()
        }
    }

    // Whether `other` holds wherever `self` does, as far as the numbers of
    // two tests on one expression tell.
    fn implies(&self, other: &Self) -> bool {
        if self.left != other.left {
            return false;
        }
        if self == other {
            return true;
        }
        let (Ok(mine), Ok(theirs)) = (self.right.parse::<i64>(), other.right.parse::<i64>()) else {
            return false;
        };
        match (self.relation, other.relation) {
            (Relation::Equal, Relation::Equal) => mine == theirs,
            (Relation::Equal, Relation::NotEqual) => mine != theirs,
            (Relation::Equal, Relation::Less) => mine < theirs,
            (Relation::Equal | Relation::AtLeast, Relation::AtLeast) => mine >= theirs,
            (Relation::Less, Relation::Less | Relation::NotEqual) => mine <= theirs,
            (Relation::AtLeast, Relation::NotEqual) => mine > theirs,
            _ => false,
        }
    }

    fn text(&self) -> String {
        let Self {
            left,
            relation,
            right,
        } = self;
        match (relation, right.as_str()) {
            (Relation::NotEqual, "0") => left.clone(),
            (Relation::Equal, "0") => format!("!{left}"),
            (Relation::Equal, _) => format!("{left} == {right}"),
            (Relation::NotEqual, _) => format!("{left} != {right}"),
            (Relation::Less, _) => format!("{left} < {right}"),
            (Relation::AtLeast, _) => format!("{left} >= {right}"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Condition {
    Test(Test),
    // `ALWAYS` when it holds none.
    All(Vec<Self>),
    // `NEVER` when it holds none.
    Any(Vec<Self>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Junction {
    All,
    Any,
}

impl Condition {
    pub(crate) const ALWAYS: Self = Self::All(Vec::new());
    pub(crate) const NEVER: Self = Self::Any(Vec::new());

    pub(crate) fn is_always(&self) -> bool {
        *self == Self::ALWAYS
    }

    pub(crate) fn is_never(&self) -> bool {
        *self == Self::NEVER
    }

    // Where the integer expression `text` is not zero.
    pub(crate) fn flag(text: &str) -> Self {
        Self::test(text, Relation::NotEqual, "0")
    }

    // Where `left op right` holds; none for an `op` that compares nothing.
    pub(crate) fn compare(op: BinaryOperator, left: &str, right: &str) -> Option<Self> {
        let (left, right, relation) = match op {
            BinaryOperator::Equal => (left, right, Relation::Equal),
            BinaryOperator::NotEqual => (left, right, Relation::NotEqual),
            BinaryOperator::Less => (left, right, Relation::Less),
            BinaryOperator::GreaterEqual => (left, right, Relation::AtLeast),
            BinaryOperator::Greater => (right, left, Relation::Less),
            BinaryOperator::LessEqual => (right, left, Relation::AtLeast),
            _ => return None,
        };
        Some(Self::test(left, relation, right))
    }

    fn test(left: &str, relation: Relation, right: &str) -> Self {
        let numbers = (left.parse::<i64>(), right.parse::<i64>());
        if let (Ok(a), Ok(b)) = numbers {
            let holds = match relation {
                Relation::Equal => a == b,
                Relation::NotEqual => a != b,
                Relation::Less => a < b,
                Relation::AtLeast => a >= b,
            };
            return if holds { Self::ALWAYS } else { Self::NEVER };
        }
        if left == right {
            return match relation {
                Relation::Equal | Relation::AtLeast => Self::ALWAYS,
                Relation::NotEqual | Relation::Less => Self::NEVER,
            };
        }
        // A number goes to the right: `n < x` is `x >= n + 1`.
        let (left, relation, right) = match (numbers.0, relation) {
            (Ok(number), Relation::Less) => (
                right,
                Relation::AtLeast,
                number.saturating_add(1).to_string(),
            ),
            (Ok(number), Relation::AtLeast) => {
                (right, Relation::Less, number.saturating_add(1).to_string())
            }
            (Ok(_), Relation::Equal | Relation::NotEqual) => (right, relation, left.to_string()),
            (Err(_), _) => (left, relation, right.to_string()),
        };
        Self::Test(Test {
            left: left.to_string(),
            relation,
            right,
        })
    }

    pub(crate) fn inverse(&self) -> Self {
        match self {
            Self::Test(test) => Self::Test(test.inverse()),
            Self::All(items) => Self::Any(sorted(items.iter().map(Self::inverse).collect())),
            Self::Any(items) => Self::All(sorted(items.iter().map(Self::inverse).collect())),
        }
    }

    pub(crate) fn all(items: impl IntoIterator<Item = Self>) -> Self {
        Self::join(Junction::All, items)
    }

    pub(crate) fn any(items: impl IntoIterator<Item = Self>) -> Self {
        Self::join(Junction::Any, items)
    }

    // Whether `other` holds wherever `self` does. A false answer may only
    // mean that the rules here do not see it.
    fn implies(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Test(test), Self::Test(other)) => test.implies(other),
            (Self::Any(items), _) => items.iter().all(|item| item.implies(other)),
            (_, Self::All(others)) => others.iter().all(|other| self.implies(other)),
            (Self::All(items), Self::Test(_)) => items.iter().any(|item| item.implies(other)),
            (Self::All(items), Self::Any(others)) => {
                others.iter().any(|other| self.implies(other))
                    || items.iter().any(|item| item.implies(other))
            }
            (Self::Test(_), Self::Any(others)) => others.iter().any(|other| self.implies(other)),
        }
    }

    // `self` where all of `facts` hold: what they decide of it is gone.
    pub(crate) fn given(&self, facts: &[Self]) -> Self {
        if facts.iter().any(|fact| fact.implies(self)) {
            return Self::ALWAYS;
        }
        let inverse = self.inverse();
        if facts.iter().any(|fact| fact.implies(&inverse)) {
            return Self::NEVER;
        }
        match self {
            Self::Test(_) => self.clone(),
            Self::All(items) => Self::all(items.iter().map(|item| item.given(facts))),
            Self::Any(items) => Self::any(items.iter().map(|item| item.given(facts))),
        }
    }

    fn members(junction: Junction, item: Self) -> Vec<Self> {
        match (junction, item) {
            (Junction::All, Self::All(items)) | (Junction::Any, Self::Any(items)) => items,
            (_, item) => vec![item],
        }
    }

    fn join(junction: Junction, items: impl IntoIterator<Item = Self>) -> Self {
        let mut items: Vec<Self> = items
            .into_iter()
            .flat_map(|item| Self::members(junction, item))
            .collect();
        items = sorted(items);
        let (build, decided): (fn(Vec<Self>) -> Self, Self) = match junction {
            Junction::All => (Self::All, Self::NEVER),
            Junction::Any => (Self::Any, Self::ALWAYS),
        };
        // What an item may take from the others: in `any` it matters only
        // where none of them holds.
        let fact = |item: &Self| match junction {
            Junction::All => item.clone(),
            Junction::Any => item.inverse(),
        };
        let mut index = 0;
        while index < items.len() {
            let item = items.remove(index);
            let facts: Vec<Self> = items.iter().map(fact).collect();
            let left = item.given(&facts);
            if left == decided {
                return decided;
            }
            let changed = left != item;
            let members = Self::members(junction, left);
            if changed {
                items.extend(members);
                items = sorted(items);
                index = 0;
            } else {
                items.splice(index..index, members);
                index += 1;
            }
        }
        match <[Self; 1]>::try_from(items) {
            Ok([only]) => only,
            Err(items) => build(items),
        }
    }

    // How many tests it makes.
    pub(crate) fn tests(&self) -> usize {
        match self {
            Self::Test(_) => 1,
            Self::All(items) | Self::Any(items) => items.iter().map(Self::tests).sum(),
        }
    }

    pub(crate) fn text(&self) -> String {
        let join = |items: &[Self], symbol: &str| {
            let texts: Vec<String> = items
                .iter()
                .map(|item| match item {
                    Self::Any(_) => format!("({})", item.text()),
                    _ => item.text(),
                })
                .collect();
            texts.join(symbol)
        };
        match self {
            Self::Test(test) => test.text(),
            Self::All(items) if items.is_empty() => "1".to_string(),
            Self::Any(items) if items.is_empty() => "0".to_string(),
            Self::All(items) => join(items, " && "),
            Self::Any(items) => join(items, " || "),
        }
    }
}

fn sorted(mut items: Vec<Condition>) -> Vec<Condition> {
    items.sort_unstable();
    items.dedup();
    items
}
