//! The code that only an app's shaders need, linked by the page that has such
//! shaders.
//!
//! Their check carries naga's parser, its validator and its GLSL writer, a
//! large part of a page's WebAssembly. Nothing but [`enable_app_shaders`]
//! names this code here, so a page that never calls that function does not
//! link it.

use std::sync::{Arc, OnceLock};

use crate::{
    app_shader::{AppShader, AppShaderError, AppShaderFacts, AppShaderKind, AppShaderTarget},
    draw_costs::{DrawCosts, EstimatedDrawCosts},
};

type Check = fn(&str, AppShaderKind, AppShaderTarget) -> Result<AppShaderFacts, AppShaderError>;

struct AppShaderCode {
    check: Check,
    draw_costs: fn() -> Arc<dyn DrawCosts>,
}

static CODE: OnceLock<AppShaderCode> = OnceLock::new();

/// Lets [`check_app_shader`] check shaders and [`app_draw_costs`] tell what
/// they cost. A second call does nothing. What makes an app's shader calls it,
/// so an app does not have to.
pub fn enable_app_shaders() {
    CODE.get_or_init(|| AppShaderCode {
        check: |source, kind, target| {
            AppShader::parse(source, kind, target).map(|shader| shader.facts)
        },
        draw_costs: || Arc::new(EstimatedDrawCosts::default()),
    });
}

/// Checks `source` as [`AppShader::parse`] does, for a renderer that links the
/// check by use: [`AppShaderError::NotEnabled`] before [`enable_app_shaders`].
pub fn check_app_shader(
    source: &str,
    kind: AppShaderKind,
    target: AppShaderTarget,
) -> Result<AppShaderFacts, AppShaderError> {
    let code = CODE.get().ok_or(AppShaderError::NotEnabled)?;
    (code.check)(source, kind, target)
}

/// A new [`EstimatedDrawCosts`], for a renderer that links it by use: `None`
/// before [`enable_app_shaders`].
#[must_use]
pub fn app_draw_costs() -> Option<Arc<dyn DrawCosts>> {
    CODE.get().map(|code| (code.draw_costs)())
}
