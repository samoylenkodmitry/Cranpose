#![allow(
    clippy::disallowed_methods,
    reason = "a build script reads cargo's environment"
)]

#[cfg(feature = "hyphenation")]
#[path = "build_support/hyphenation_dictionaries.rs"]
mod hyphenation_dictionaries;

#[cfg(feature = "hyphenation")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-changed=build_support");
    hyphenation_dictionaries::write()
}

#[cfg(not(feature = "hyphenation"))]
fn main() {
    println!("cargo::rerun-if-changed=build.rs");
}
