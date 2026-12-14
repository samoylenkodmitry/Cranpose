//! Precompiled backend bytecode (`.metallib` / SPIR-V / external binary) for
//! [`crate::RuntimeShader`] and general shader stages.

use std::borrow::Cow;

/// Compiler identifier for built-in Naga SPIR-V precompilation.
pub const PRECOMPILED_COMPILER_NAGA_SPV: &str = "naga-spv";
/// Compiler identifier for built-in Naga MSL + Apple `metal`/`metallib` precompilation.
pub const PRECOMPILED_COMPILER_NAGA_MSL: &str = "naga-msl";
/// Compiler identifier for built-in Naga folded WGSL precompilation.
pub const PRECOMPILED_COMPILER_NAGA_WGSL: &str = "naga-wgsl";

/// Target identifier for Vulkan SPIR-V bytecode.
pub const PRECOMPILED_TARGET_VULKAN_SPIRV: &str = "vulkan-spirv";
/// Target identifier for macOS Apple Metal `.metallib` archives.
pub const PRECOMPILED_TARGET_MACOS_METAL: &str = "macos-metal";
/// Target identifier for iOS device Apple Metal `.metallib` archives.
pub const PRECOMPILED_TARGET_IOS_METAL: &str = "ios-metal";
/// Target identifier for iOS Simulator Apple Metal `.metallib` archives.
pub const PRECOMPILED_TARGET_IOS_SIM_METAL: &str = "ios-sim-metal";
/// Target identifier for WebGPU folded WGSL modules.
pub const PRECOMPILED_TARGET_WEB_WGSL: &str = "web-wgsl";

/// Stable key identifying one precompiled shader entry point across build-time
/// compilers and runtime passthrough or custom backends.
///
/// Including `compiler_id` and `target` alongside `(source_hash, overrides_hash,
/// entry)` prevents cross-architecture and cross-compiler collisions when one
/// binary carries artifacts for multiple backends or GPU generations.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct PrecompiledStageKey {
    /// FNV-1a-64 hash of the canonical WGSL module source text.
    pub source_hash: u64,
    /// Canonical hash of pipeline `override` constants (`0` when unspecialized).
    pub overrides_hash: u64,
    /// WGSL entry-point identifier inside the source module.
    pub entry: Cow<'static, str>,
    /// Offline compiler identifier (for example [`PRECOMPILED_COMPILER_NAGA_SPV`]).
    pub compiler_id: Cow<'static, str>,
    /// Target backend or GPU architecture tag (for example [`PRECOMPILED_TARGET_VULKAN_SPIRV`]).
    pub target: Cow<'static, str>,
}

impl PrecompiledStageKey {
    /// Constructs a stage lookup key from its five identity components.
    pub fn new(
        source_hash: u64,
        overrides_hash: u64,
        entry: impl Into<Cow<'static, str>>,
        compiler_id: impl Into<Cow<'static, str>>,
        target: impl Into<Cow<'static, str>>,
    ) -> Self {
        Self {
            source_hash,
            overrides_hash,
            entry: entry.into(),
            compiler_id: compiler_id.into(),
            target: target.into(),
        }
    }
}

/// Target-specific bytecode or folded source carried by a [`PrecompiledStage`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PrecompiledStagePayload {
    /// Apple Metal `.metallib` AIR archive bytes.
    MetalLib(Cow<'static, [u8]>),
    /// Little-endian 4-byte-aligned SPIR-V or external backend binary words.
    BinaryWords(Cow<'static, [u8]>),
    /// Folded WGSL source for WebGPU or custom WGSL backends.
    Wgsl(Cow<'static, str>),
}

/// Precompiled bytecode or folded source for a single shader entry point.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrecompiledStage {
    /// Entry-point symbol inside [`Self::payload`].
    pub compiled_entry: Cow<'static, str>,
    /// Stable hash of the underlying library or module payload so entry points
    /// sharing one `.metallib` or SPIR-V module reuse a single GPU shader module.
    pub library_hash: u64,
    /// Target bytecode or folded source payload.
    pub payload: PrecompiledStagePayload,
}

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
