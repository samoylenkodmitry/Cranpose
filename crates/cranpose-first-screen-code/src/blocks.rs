//! The blocks of a module's code, which the marks count.

use wasmparser::Operator;

// Whether a block starts after `op`, from which the code can go on without
// the code before it having run. One more starts with each function.
pub(crate) fn starts_after(op: &Operator<'_>) -> bool {
    matches!(
        op,
        Operator::End
            | Operator::Loop { .. }
            | Operator::If { .. }
            | Operator::Else
            | Operator::BrIf { .. }
            | Operator::BrOnNull { .. }
            | Operator::BrOnNonNull { .. }
            | Operator::BrOnCast { .. }
            | Operator::BrOnCastFail { .. }
            | Operator::Catch { .. }
            | Operator::CatchAll
            | Operator::Delegate { .. }
    )
}

pub(crate) struct Marks<'a>(std::slice::Iter<'a, u8>);

impl<'a> Marks<'a> {
    pub(crate) fn of(marks: &'a [u8]) -> Self {
        Self(marks.iter())
    }

    pub(crate) fn next_ran(&mut self) -> bool {
        self.0.next().is_none_or(|&mark| mark != 0)
    }
}
