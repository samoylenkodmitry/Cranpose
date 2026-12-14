use std::rc::Rc;

use crate::{error::ScriptError, lang::ast::Stmt};

#[derive(Clone, Debug)]
pub(crate) struct ScriptFuncDef {
    pub(crate) name: String,
    pub(crate) params: Vec<String>,
    pub(crate) body: Vec<Stmt>,
}

/// Captured script closure that a host can invoke later during composition,
/// input events, or custom canvas draw callbacks.
#[derive(Clone, Debug)]
pub struct ScriptClosure {
    pub(crate) params: Vec<String>,
    pub(crate) body: Rc<Vec<Stmt>>,
    pub(crate) captured: Vec<(String, ScriptValue)>,
    pub(crate) funcs: Rc<Vec<ScriptFuncDef>>,
}

impl ScriptClosure {
    /// Returns the number of parameters expected by this closure.
    pub fn param_count(&self) -> usize {
        self.params.len()
    }
}

/// Dynamically typed value exchanged between the CranScript VM and a host.
#[derive(Clone, Debug)]
pub enum ScriptValue {
    /// Signed 64-bit integer.
    Int(i64),
    /// Double-precision floating-point number.
    Float(f64),
    /// Boolean value.
    Bool(bool),
    /// UTF-8 string.
    Str(String),
    /// Ordered list of values.
    List(Vec<Self>),
    /// Opaque tagged host object handle.
    Opaque(u32),
    /// Captured closure value.
    Closure(ScriptClosure),
    /// Absence of a value (`null`).
    Null,
}

impl ScriptValue {
    /// Coerces an integer, float, or boolean into `i64`.
    pub fn as_i64(&self) -> Result<i64, ScriptError> {
        match self {
            Self::Int(v) => Ok(*v),
            Self::Float(v) => {
                if !v.is_finite() {
                    return Err(ScriptError::Runtime("expected finite number".to_string()));
                }
                #[expect(
                    clippy::cast_possible_truncation,
                    reason = "script float-to-int coercion matches CranScript semantics"
                )]
                Ok(*v as i64)
            }
            Self::Bool(b) => Ok(i64::from(*b)),
            _ => Err(ScriptError::Runtime(format!(
                "expected int, got {}",
                self.to_display()
            ))),
        }
    }

    /// Coerces a float or integer into `f64`.
    pub fn as_f64(&self) -> Result<f64, ScriptError> {
        match self {
            Self::Float(v) => Ok(*v),
            Self::Int(v) =>
            {
                #[expect(
                    clippy::cast_precision_loss,
                    reason = "script numeric arithmetic widens i64 to f64"
                )]
                Ok(*v as f64)
            }
            _ => Err(ScriptError::Runtime(format!(
                "expected number, got {}",
                self.to_display()
            ))),
        }
    }

    /// Coerces a float or integer into `f32`.
    pub fn as_f32(&self) -> Result<f32, ScriptError> {
        #[expect(
            clippy::cast_possible_truncation,
            reason = "UI layout and color parameters use f32"
        )]
        self.as_f64().map(|v| v as f32)
    }

    /// Returns the raw `u32` tag when this value is [`ScriptValue::Opaque`].
    pub const fn as_opaque(&self) -> Option<u32> {
        match self {
            Self::Opaque(id) => Some(*id),
            _ => None,
        }
    }

    /// Clones the inner [`ScriptClosure`] when this value is a closure.
    pub fn as_closure(&self) -> Option<ScriptClosure> {
        match self {
            Self::Closure(c) => Some(c.clone()),
            _ => None,
        }
    }

    /// Returns the string slice when this value is [`ScriptValue::Str`].
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Str(s) => Some(s.as_str()),
            _ => None,
        }
    }

    /// Evaluates truthiness according to CranScript rules.
    pub fn is_truthy(&self) -> bool {
        match self {
            Self::Bool(b) => *b,
            Self::Int(v) => *v != 0,
            Self::Float(v) => *v != 0.0,
            Self::Str(s) => !s.is_empty(),
            Self::List(items) => !items.is_empty(),
            Self::Opaque(_) | Self::Closure(_) => true,
            Self::Null => false,
        }
    }

    /// Formats this value as a user-visible string.
    pub fn to_display(&self) -> String {
        match self {
            Self::Int(v) => v.to_string(),
            Self::Float(v) => format!("{v:.6}")
                .trim_end_matches('0')
                .trim_end_matches('.')
                .to_string(),
            Self::Bool(b) => if *b { "true" } else { "false" }.to_string(),
            Self::Str(s) => s.clone(),
            Self::List(items) => {
                let parts: Vec<String> = items.iter().map(Self::to_display).collect();
                format!("[{}]", parts.join(", "))
            }
            Self::Opaque(id) => format!("<handle:{id}>"),
            Self::Closure(_) => "<closure>".to_string(),
            Self::Null => "null".to_string(),
        }
    }
}
