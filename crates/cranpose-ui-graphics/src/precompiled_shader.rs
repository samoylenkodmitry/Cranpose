//! Precompiled backend bytecode (`.metallib` / SPIR-V) for [`crate::RuntimeShader`].

use std::borrow::Cow;

/// Precompiled GPU shader bytecode and static analysis facts produced at build
/// time (for example by `cranpose-shader-precompile`).
///
/// When the active GPU device exposes `PASSTHROUGH_SHADERS` and a matching
/// backend blob is present, the renderer loads it directly — bypassing runtime
/// WGSL parsing, Naga validation, and backend source translation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrecompiledShader {
    /// Vertex entry-point name inside the precompiled library (usually `"fullscreen_vs"`).
    pub vertex_entry: Cow<'static, str>,
    /// Fragment entry-point name inside the precompiled library (for example `"effect_fs"`).
    pub fragment_entry: Cow<'static, str>,
    /// Precompiled Apple Metal library bytes (`.metallib`, AIR bytecode).
    pub metallib: Option<Cow<'static, [u8]>>,
    /// Precompiled Vulkan SPIR-V bytecode (little-endian 32-bit words).
    pub spirv: Option<Cow<'static, [u8]>>,
    /// Pre-folded, compacted WGSL source for WebGPU targets (dead branches and
    /// unused helpers already pruned from specialized override constants).
    pub wgsl: Option<Cow<'static, str>>,
    /// Stable hash of the shared library payload so multiple entry points in one
    /// `.metallib` reuse a single GPU `MTLLibrary` module.
    pub library_hash: u64,
    /// True when build-time tooling also translated this shader's pipeline into
    /// a native Apple GPU `MTLBinaryArchive` (`metal-tt`), allowing instant
    /// synchronous pipeline creation when the archive is registered for the
    /// active GPU.
    pub metal_binary_archive: bool,
    /// Build-time verified independence of `@builtin(position)` in the fragment stage.
    pub position_independent: bool,
    /// Build-time verified flag for whether the shader queries `textureDimensions` of its input.
    pub sizes_input: bool,
}
