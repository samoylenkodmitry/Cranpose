//! Internal gate-by-use registry for built-in runtime shader sources, WebGPU
//! pre-folded variants, and WebGL GLSL templates.

use std::sync::{
    Mutex, PoisonError,
    atomic::{AtomicUsize, Ordering},
};

use crate::PrecompiledShader;

#[cfg(all(target_arch = "wasm32", feature = "web-gpu-shaders"))]
mod gl_templates {
    #![allow(
        dead_code,
        reason = "each shader static is linked only if its effect constructor is used"
    )]
    include!(concat!(env!("OUT_DIR"), "/ui_graphics_gl_templates.rs"));
}

/// Shader stage of a [`RuntimeGlslTemplate`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RuntimeGlslStage {
    /// Vertex stage.
    Vertex,
    /// Fragment stage.
    Fragment,
}

/// Scalar type of a preprocessor macro inside a [`RuntimeGlslTemplate`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RuntimeGlslMacroKind {
    /// Boolean (`0` or `1`).
    Bool,
    /// Signed 32-bit integer.
    Sint,
    /// Unsigned 32-bit integer.
    Uint,
    /// 32-bit floating-point constant.
    Float,
}

/// Bind group and binding index referenced by a [`RuntimeGlslTemplate`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RuntimeGlslBinding {
    /// Bind group index.
    pub group: u32,
    /// Binding slot inside [`Self::group`].
    pub binding: u32,
}

/// Pipeline override constant mapped to a GLSL `#define` macro.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RuntimeGlslMacro {
    /// WGSL `override` identifier.
    pub constant: &'static str,
    /// Preprocessor macro name (`CP_*`).
    pub name: &'static str,
    /// Constant scalar kind.
    pub kind: RuntimeGlslMacroKind,
}

/// Uniform or storage buffer block declared by a [`RuntimeGlslTemplate`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RuntimeGlslBlock {
    /// GLSL uniform/storage block name.
    pub name: &'static str,
    /// True for a storage buffer block; false for a uniform buffer block.
    pub storage: bool,
    /// Resource binding slot.
    pub binding: RuntimeGlslBinding,
}

/// Sampled texture binding declared by a [`RuntimeGlslTemplate`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RuntimeGlslTexture {
    /// GLSL sampler uniform name.
    pub name: &'static str,
    /// True for a storage texture binding; false for a sampled texture.
    pub storage: bool,
    /// Texture resource binding slot.
    pub binding: RuntimeGlslBinding,
    /// Paired sampler binding slot, when present.
    pub sampler: Option<RuntimeGlslBinding>,
}

/// Renderer-agnostic static description of one WebGL2 GLSL stage template.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RuntimeGlslTemplate {
    /// WGSL entry-point identifier.
    pub entry_point: &'static str,
    /// Pipeline stage.
    pub stage: RuntimeGlslStage,
    /// Compact GLSL source fragments concatenated at pipeline build time.
    pub glsl: &'static [&'static str],
    /// Override-to-macro mappings.
    pub macros: &'static [RuntimeGlslMacro],
    /// Buffer block bindings.
    pub blocks: &'static [RuntimeGlslBlock],
    /// Texture/sampler bindings.
    pub textures: &'static [RuntimeGlslTexture],
    /// Inter-stage varying names and locations.
    pub varyings: &'static [(&'static str, u32)],
    /// Number of clip distances declared by the stage.
    pub clip_distance_count: u32,
}

/// Lookup function returning a precompiled variant for `(source_hash, overrides_hash)`.
pub type PrecompiledVariantProvider = fn(u64, u64) -> Option<PrecompiledShader>;

struct RegisteredGlTemplates {
    name: &'static str,
    source_hash: u64,
    source_len: usize,
    templates: &'static [RuntimeGlslTemplate],
}

static SOURCES: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());
static SOURCE_COUNT: AtomicUsize = AtomicUsize::new(0);

static PRECOMPILED_PROVIDERS: Mutex<Vec<PrecompiledVariantProvider>> = Mutex::new(Vec::new());
static PRECOMPILED_PROVIDER_COUNT: AtomicUsize = AtomicUsize::new(0);

static GL_TEMPLATES: Mutex<Vec<RegisteredGlTemplates>> = Mutex::new(Vec::new());
static GL_TEMPLATE_COUNT: AtomicUsize = AtomicUsize::new(0);

/// Runs `register` only when a web GPU renderer (`web-gpu-shaders`) is linked.
#[inline]
pub fn register_web_gpu_shader(register: impl FnOnce()) {
    #[cfg(feature = "web-gpu-shaders")]
    register();
    #[cfg(not(feature = "web-gpu-shaders"))]
    drop(register);
}

/// Registers a built-in runtime shader WGSL source for warm-up and pending first-screen flushes.
pub fn register_runtime_shader_source(source: &'static str) {
    let mut sources = SOURCES.lock().unwrap_or_else(PoisonError::into_inner);
    if !sources.iter().any(|existing| {
        std::ptr::eq(existing.as_ptr(), source.as_ptr()) && existing.len() == source.len()
    }) {
        sources.push(source);
        SOURCE_COUNT.store(sources.len(), Ordering::Release);
    }
}

/// Returns the number of registered built-in runtime shader WGSL sources.
#[inline]
pub fn registered_runtime_shader_source_count() -> usize {
    SOURCE_COUNT.load(Ordering::Acquire)
}

/// Returns all built-in runtime shader WGSL sources registered so far.
pub fn registered_runtime_shader_sources() -> Vec<&'static str> {
    if SOURCE_COUNT.load(Ordering::Acquire) == 0 {
        return Vec::new();
    }
    SOURCES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}

/// Registers a precompiled runtime shader provider (such as pre-folded WebGPU presets).
pub fn register_runtime_precompiled_provider(provider: PrecompiledVariantProvider) {
    let mut providers = PRECOMPILED_PROVIDERS
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if !providers
        .iter()
        .any(|&existing| existing as usize == provider as usize)
    {
        providers.push(provider);
        PRECOMPILED_PROVIDER_COUNT.store(providers.len(), Ordering::Release);
    }
}

/// Looks up `(source_hash, overrides_hash)` across all registered precompiled shader providers.
pub fn lookup_registered_precompiled(
    source_hash: u64,
    overrides_hash: u64,
) -> Option<PrecompiledShader> {
    if PRECOMPILED_PROVIDER_COUNT.load(Ordering::Acquire) == 0 {
        return None;
    }
    let providers: Vec<PrecompiledVariantProvider> = PRECOMPILED_PROVIDERS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    for provider in providers {
        if let Some(precompiled) = provider(source_hash, overrides_hash) {
            return Some(precompiled);
        }
    }
    None
}

/// Registers build-time WebGL GLSL templates for one built-in runtime shader.
pub fn register_runtime_gl_templates(
    name: &'static str,
    source_hash: u64,
    source_len: usize,
    templates: &'static [RuntimeGlslTemplate],
) {
    let mut list = GL_TEMPLATES.lock().unwrap_or_else(PoisonError::into_inner);
    if !list
        .iter()
        .any(|entry| entry.source_hash == source_hash && entry.source_len == source_len)
    {
        list.push(RegisteredGlTemplates {
            name,
            source_hash,
            source_len,
            templates,
        });
        GL_TEMPLATE_COUNT.store(list.len(), Ordering::Release);
    }
}

/// Looks up registered build-time WebGL GLSL templates for `(source_hash, source_len)`.
pub fn lookup_registered_gl_templates(
    source_hash: u64,
    source_len: usize,
) -> Option<(&'static str, &'static [RuntimeGlslTemplate])> {
    if GL_TEMPLATE_COUNT.load(Ordering::Acquire) == 0 {
        return None;
    }
    let list = GL_TEMPLATES.lock().unwrap_or_else(PoisonError::into_inner);
    list.iter()
        .find(|entry| entry.source_hash == source_hash && entry.source_len == source_len)
        .map(|entry| (entry.name, entry.templates))
}

macro_rules! register_graphics_builtin_once {
    ($name:literal, $wgsl:expr, $tmpl:ident) => {{
        #[cfg(target_arch = "wasm32")]
        {
            static REGISTERED: std::sync::Once = std::sync::Once::new();
            REGISTERED.call_once(|| {
                #[cfg(feature = "web-gpu-shaders")]
                {
                    let (hash, len) =
                        const { crate::framework_shaders::runtime_module_identity($name) };
                    register_runtime_gl_templates($name, hash, len, gl_templates::$tmpl);
                }
                register_runtime_shader_source($wgsl);
            });
        }
    }};
}

/// Registers `LIQUID_GLASS_WGSL` and its WebGL GLSL templates once on `wasm32`.
pub fn register_liquid_glass_shader() {
    register_graphics_builtin_once!("LIQUID_GLASS", crate::LIQUID_GLASS_WGSL, LIQUID_GLASS);
}

pub(crate) fn register_gradient_blur_shader() {
    register_graphics_builtin_once!("GRADIENT_BLUR", crate::GRADIENT_BLUR_WGSL, GRADIENT_BLUR);
}

pub(crate) fn register_gradient_cut_mask_shader() {
    register_graphics_builtin_once!(
        "GRADIENT_CUT_MASK",
        crate::GRADIENT_CUT_MASK_WGSL,
        GRADIENT_CUT_MASK
    );
}

pub(crate) fn register_rounded_alpha_mask_shader() {
    register_graphics_builtin_once!(
        "ROUNDED_ALPHA_MASK",
        crate::ROUNDED_ALPHA_MASK_WGSL,
        ROUNDED_ALPHA_MASK
    );
}

pub(crate) fn register_gradient_fade_dst_out_shader() {
    register_graphics_builtin_once!(
        "GRADIENT_FADE_DST_OUT",
        crate::GRADIENT_FADE_DST_OUT_WGSL,
        GRADIENT_FADE_DST_OUT
    );
}

#[cfg(test)]
#[path = "tests/runtime_shader_registry_tests.rs"]
mod tests;
