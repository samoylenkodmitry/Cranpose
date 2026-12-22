//! The check of an app's shaders, linked by the page that has such shaders.
//!
//! The check carries naga's parser, its validator and its GLSL writer, a large
//! part of a page's WebAssembly. Nothing but [`enable_app_shaders`] names it
//! here, so a page that never calls that function does not link it.

use std::sync::OnceLock;

use crate::app_shader::{
    AppShader, AppShaderError, AppShaderFacts, AppShaderKind, AppShaderTarget,
};

type Check = fn(&str, AppShaderKind, AppShaderTarget) -> Result<AppShaderFacts, AppShaderError>;

static CHECK: OnceLock<Check> = OnceLock::new();

/// Lets [`check_app_shader`] check shaders. A second call does nothing. What
/// makes an app's shader calls it, so an app does not have to.
pub fn enable_app_shaders() {
    CHECK.get_or_init(|| {
        |source, kind, target| AppShader::parse(source, kind, target).map(|shader| shader.facts)
    });
}

/// Checks `source` as [`AppShader::parse`] does, for a renderer that links the
/// check by use: [`AppShaderError::NotEnabled`] before [`enable_app_shaders`].
pub fn check_app_shader(
    source: &str,
    kind: AppShaderKind,
    target: AppShaderTarget,
) -> Result<AppShaderFacts, AppShaderError> {
    let check = CHECK.get().ok_or(AppShaderError::NotEnabled)?;
    check(source, kind, target)
}
