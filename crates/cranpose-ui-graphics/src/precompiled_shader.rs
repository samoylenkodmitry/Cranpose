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

/// The 32-bit words of a SPIR-V module or of another backend's binary.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PrecompiledWords {
    /// Four little-endian bytes for each word.
    Plain(Cow<'static, [u8]>),
    /// One to five bytes for each word, from [`Self::pack`]. Most words of
    /// SPIR-V are small numbers, so a module takes about half the space.
    Packed(Cow<'static, [u8]>),
}

impl PrecompiledWords {
    /// The bytes of [`Self::Packed`] for the little-endian words in `plain`:
    /// seven bits of a word in each byte, the lowest first, with the top bit
    /// set where the word goes on.
    pub fn pack(plain: &[u8]) -> Vec<u8> {
        let mut packed = Vec::with_capacity(plain.len());
        for mut word in little_endian_words(plain) {
            while word >= GOES_ON.into() {
                packed.push(word.to_le_bytes()[0] | GOES_ON);
                word >>= PACKED_BITS;
            }
            packed.push(word.to_le_bytes()[0]);
        }
        packed
    }

    /// Whether these bytes are at least `count` words, the last one whole.
    pub fn holds(&self, count: usize) -> bool {
        match self {
            Self::Plain(bytes) => bytes.len().is_multiple_of(4) && bytes.len() / 4 >= count,
            Self::Packed(bytes) => {
                bytes.last().is_none_or(|&byte| byte < GOES_ON)
                    && last_bytes(bytes).take(count).count() == count
            }
        }
    }

    /// The words as a driver reads them.
    pub fn to_words(&self) -> Vec<u32> {
        match self {
            Self::Plain(bytes) => little_endian_words(bytes).collect(),
            Self::Packed(bytes) => unpack(bytes),
        }
    }
}

const PACKED_BITS: u32 = 7;
const GOES_ON: u8 = 1 << PACKED_BITS;

fn little_endian_words(bytes: &[u8]) -> impl Iterator<Item = u32> + use<'_> {
    let (words, _) = bytes.as_chunks::<4>();
    words.iter().map(|&word| u32::from_le_bytes(word))
}

fn last_bytes(packed: &[u8]) -> impl Iterator<Item = &u8> {
    packed.iter().filter(|&&byte| byte < GOES_ON)
}

fn unpack(packed: &[u8]) -> Vec<u32> {
    let mut words = Vec::with_capacity(last_bytes(packed).count());
    let (mut word, mut shift) = (0, 0);
    for &byte in packed {
        word |= u32::from(byte & !GOES_ON).wrapping_shl(shift);
        if byte < GOES_ON {
            words.push(word);
            (word, shift) = (0, 0);
        } else {
            shift += PACKED_BITS;
        }
    }
    words
}

/// Target-specific bytecode or folded source carried by a [`PrecompiledStage`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PrecompiledStagePayload {
    /// Apple Metal `.metallib` AIR archive bytes.
    MetalLib(Cow<'static, [u8]>),
    /// SPIR-V or external backend binary words.
    BinaryWords(PrecompiledWords),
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
    /// Precompiled Vulkan SPIR-V bytecode.
    pub spirv: Option<PrecompiledWords>,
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
    /// About how many operations the fragment stage runs for one pixel,
    /// counted from the module at build time. The renderer cuts a draw that
    /// this says a GPU needs too long for.
    pub operations: u64,
}
