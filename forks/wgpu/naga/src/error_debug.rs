//! What `{:?}` prints for the errors of naga and of `wgpu-core`.
//!
//! `Error` requires `Debug`, so the table of a boxed error holds the `Debug` of
//! that error and, through its fields, of every type below it. An app carries
//! all of that code. In a release build `{:?}` prints the name of the variant and
//! the error's text, and then the same of its cause. A build with debug
//! assertions prints the fields.
//!
//! An enum with a `cfg` on a variant keeps `derive(Debug)`: the rules below would
//! name a variant that the build leaves out.

macro_rules_attribute::attribute_alias! {
    #[apply(error_debug!)] =
        #[cfg_attr(debug_assertions, derive(Debug))]
        #[cfg_attr(not(debug_assertions), macro_rules_attribute::macro_rules_derive(error_name))];
}

#[doc(hidden)]
#[macro_export]
macro_rules! error_name {
    (
        $(#[$_attribute:meta])*
        $_vis:vis enum $error:ident {
            $(
                $(#[$_variant_attribute:meta])*
                $variant:ident $(($($_fields:tt)*))? $({ $($_named_fields:tt)* })?
            ),* $(,)?
        }
    ) => {
        impl core::fmt::Debug for $error {
            fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
                let name = match self {
                    $(Self::$variant { .. } => stringify!($variant),)*
                };
                $crate::error_debug::name_and_text(name, self, f)
            }
        }
    };
    ($(#[$_attribute:meta])* $_vis:vis struct $error:ident $($_fields:tt)*) => {
        impl core::fmt::Debug for $error {
            fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
                $crate::error_debug::name_and_text(stringify!($error), self, f)
            }
        }
    };
}

pub fn name_and_text(
    name: &str,
    error: &(dyn core::error::Error + 'static),
    f: &mut core::fmt::Formatter<'_>,
) -> core::fmt::Result {
    write!(f, "{name}({error})")?;
    match error.source() {
        Some(cause) => write!(f, ": {cause:?}"),
        None => Ok(()),
    }
}
