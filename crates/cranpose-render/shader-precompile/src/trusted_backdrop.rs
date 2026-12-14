use std::fmt;

pub use cranpose_shader_passes::{
    TrustedBackdropShaderFacts, TrustedBackdropWgslError, TrustedBackdropWgslLimits,
    validate_trusted_backdrop_module,
};
use naga::{
    front::wgsl,
    valid::{Capabilities, ValidationFlags, Validator},
};

/// Error returned by [`validate_trusted_backdrop_wgsl`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TrustedBackdropSourceError {
    /// WGSL syntax parsing failed.
    Parse(String),
    /// Standard `naga` IR validation failed (with zero extended capabilities).
    Validation(String),
    /// Trusted-WGSL compositor backdrop policy rejected the module.
    Policy(TrustedBackdropWgslError),
}

impl fmt::Display for TrustedBackdropSourceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Parse(err) => write!(f, "WGSL parse failed: {err}"),
            Self::Validation(err) => write!(f, "WGSL validation failed: {err}"),
            Self::Policy(err) => write!(f, "{err}"),
        }
    }
}

impl std::error::Error for TrustedBackdropSourceError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Policy(err) => Some(err),
            Self::Parse(_) | Self::Validation(_) => None,
        }
    }
}

/// Parses and validates a WGSL source string against the host compositor's
/// trusted-WGSL scoped backdrop policy.
///
/// Validation runs with [`Capabilities::empty()`] so shaders cannot sneak
/// vendor extensions, 64-bit atomics, push constants, or storage-texture write
/// capabilities past the compositor.
pub fn validate_trusted_backdrop_wgsl(
    source: &str,
    limits: TrustedBackdropWgslLimits,
) -> Result<TrustedBackdropShaderFacts, TrustedBackdropSourceError> {
    let module = wgsl::parse_str(source)
        .map_err(|err| TrustedBackdropSourceError::Parse(err.emit_to_string(source)))?;
    let info = Validator::new(ValidationFlags::all(), Capabilities::empty())
        .validate(&module)
        .map_err(|err| TrustedBackdropSourceError::Validation(err.emit_to_string(source)))?;
    validate_trusted_backdrop_module(&module, &info, limits)
        .map_err(TrustedBackdropSourceError::Policy)
}
