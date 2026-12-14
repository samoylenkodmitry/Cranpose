use thiserror::Error;

/// Errors returned while lexing, parsing, validating, or evaluating a script.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum ScriptError {
    /// Source text failed lexical analysis.
    #[error("lex error: {0}")]
    Lex(String),
    /// Token stream failed syntax parsing.
    #[error("parse error: {0}")]
    Parse(String),
    /// Static constructor check found an unknown PascalCase control name.
    #[error("unknown control '{0}'")]
    UnknownControl(String),
    /// Execution exceeded the configured step budget.
    #[error("step limit exceeded ({limit} steps)")]
    StepLimitExceeded {
        /// Maximum steps allowed for the invocation.
        limit: usize,
    },
    /// Call nesting exceeded the recursion depth cap.
    #[error("recursion depth exceeded ({limit})")]
    RecursionDepthExceeded {
        /// Maximum call stack depth allowed.
        limit: usize,
    },
    /// Composable function was invoked outside the composition phase.
    #[error("'{name}' can only be called during composition")]
    ComposePhaseRequired {
        /// Offending composable name.
        name: String,
    },
    /// Script referenced a dynamic shader handle or name that is not registered.
    #[error("unregistered shader handle or name '{0}'")]
    ShaderNotFound(String),
    /// Script supplied invalid or out-of-range shader uniform values.
    #[error("invalid shader uniforms: {0}")]
    InvalidShaderUniforms(String),
    /// General runtime type, bounds, or argument error.
    #[error("{0}")]
    Runtime(String),
}
