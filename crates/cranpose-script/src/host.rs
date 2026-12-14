use crate::{error::ScriptError, lang::StepBudget, value::ScriptValue};

/// Host binding interface called by the CranScript VM for globals, functions,
/// methods, and fields.
pub trait ScriptHost {
    /// Resolves an unbound global identifier (such as `Modifier`, `Color`, or `Shader`).
    fn resolve_global(&mut self, name: &str) -> Option<ScriptValue>;

    /// Intercepts a function or composable call. Returning `None` falls through
    /// to script-defined functions and pure built-in functions.
    fn call(
        &mut self,
        name: &str,
        args: Vec<ScriptValue>,
        budget: &StepBudget,
    ) -> Option<Result<ScriptValue, ScriptError>>;

    /// Dispatches a `.method(...)` call on a receiver value.
    fn method(
        &mut self,
        receiver: ScriptValue,
        name: &str,
        args: Vec<ScriptValue>,
    ) -> Result<ScriptValue, ScriptError>;

    /// Reads a `.field` property on a receiver value.
    fn field(&mut self, receiver: ScriptValue, name: &str) -> Result<ScriptValue, ScriptError>;
}
