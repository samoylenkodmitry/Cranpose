#![deny(missing_docs)]
#![doc = include_str!("../README.md")]

/// Host-provided accessibility preferences shared by animation and rendering.
///
/// ```
/// use cranpose_ui_graphics::accessibility::{
///     AccessibilityOptions, platform_accessibility_options, set_platform_accessibility_options,
/// };
///
/// set_platform_accessibility_options(AccessibilityOptions {
///     reduce_motion: true,
///     ..AccessibilityOptions::default()
/// });
/// assert!(platform_accessibility_options().reduce_motion);
/// ```
pub mod accessibility;

extern crate self as cranpose_ui_graphics;

// A framework shader as the build script wrote it: `shaders/NAME` without
// its comments.
macro_rules! framework_wgsl {
    ($name:literal) => {
        include_str!(concat!(env!("OUT_DIR"), "/shaders/", $name))
    };
}

// Backed by a named static byte array so cross-crate and ThinLTO references
// share one `.rodata` symbol instead of duplicating string literals.
macro_rules! static_framework_wgsl {
    ($($name:literal),+ $(,)?) => {{
        const TEXT: &str = concat!($(framework_wgsl!($name)),+);
        static BYTES: [u8; TEXT.len()] = {
            let mut out = [0u8; TEXT.len()];
            out.copy_from_slice(TEXT.as_bytes());
            out
        };
        match std::str::from_utf8(&BYTES) {
            Ok(text) => text,
            Err(_) => unreachable!(),
        }
    }};
}

// The text of a whole module that the renderer builds, which no code of an app
// joins. In a release build of a page its files have short names: the build
// script reads the names of these files here, and checks each module.
macro_rules! fixed_module_wgsl {
    ($($name:literal),+ $(,)?) => {
        static_framework_wgsl!($($name),+)
    };
}

// A text that joins a fixed module at run time.
macro_rules! fixed_part_wgsl {
    ($name:literal) => {
        static_framework_wgsl!($name)
    };
}

// The hash of a fixed module whose texts join at run time.
macro_rules! fixed_module_hash {
    ($($name:literal),+ $(,)?) => {
        crate::runtime_shader_source_hash(concat!($(framework_wgsl!($name)),+))
    };
}

/// A runtime shader's source: the prelude every runtime shader starts from,
/// followed by the named framework WGSL files.
macro_rules! runtime_shader_wgsl {
    ($($name:literal),+ $(,)?) => {
        static_framework_wgsl!("runtime_shader_prelude.wgsl", $($name),+)
    };
}

// Compile-time `(hash, len)` identity of a runtime shader without referencing
// its static `.rodata` bytes.
macro_rules! runtime_shader_identity {
    ($($name:literal),+ $(,)?) => {{
        const TEXT: &str = concat!(
            framework_wgsl!("runtime_shader_prelude.wgsl"),
            $(framework_wgsl!($name)),+
        );
        (crate::runtime_shader_source_hash(TEXT), TEXT.len())
    }};
}

pub mod alpha_mask;
mod app_wgsl;
pub mod backdrop_ink;
mod blurred_edge_treatment;
mod brush;
mod brush_sampler;
mod color;
pub mod compositor_backdrop;
mod content_pool;
mod dash_walk;
mod draw_group;
mod draw_placement;
mod effect_capture_rect;
pub mod float;
mod framework_shader;
pub mod framework_shaders;
mod fx_hash;
mod geometry;
mod gradient_blur;
mod hash_bits;
mod image;
/// Applies the scale, rotation and perspective of a `GraphicsLayer` to points, rectangles and
/// quads.
pub mod layer_transform;
pub mod liquid_glass;
mod liquid_glass_uniforms;
pub mod liquid_loupe;
mod liquid_widget_shaders;
#[cfg(all(target_arch = "wasm32", feature = "web-gpu-shaders"))]
pub mod look_program;
mod mask_tiles;
mod memory_headroom;
mod opaque_resting_glass;
mod path;
mod path_chains;
mod path_drawing;
mod path_fill;
mod path_recording;
mod point;
mod pointer_icon;
mod polyline_slices;
mod precompiled_shader;
mod rare_list;
mod record;
pub mod render_effect;
mod render_hash;
#[doc(hidden)]
pub mod runtime_shader_registry;
mod runtime_shader_source;
mod runtime_shader_uniforms;
mod shader_warm_up;
mod shadow;
mod shape_records;
mod shape_tables;
pub mod shared_sort;
mod slice_side;
pub mod space;
mod stroke;
mod stroke_outline;
mod substrate_spec;
mod text_primitive;
mod thread_state;
mod tile_mode;
pub mod transform;
mod typography;
pub mod unit;
mod vector_path;
mod vector_path_mask;
mod vertex_gradient;
pub mod whole;

pub use alpha_mask::*;
pub use blurred_edge_treatment::BlurredEdgeTreatment;
pub use brush::*;
pub use brush_sampler::*;
pub use color::*;
pub use compositor_backdrop::{
    BackdropCapability, BackdropClientId, BackdropContractError, BackdropScratchClass,
    BackdropScratchLedger, BackdropShaderPass, COMPOSITOR_BACKDROP_CONTRACT_VERSION,
    CompositorBackdropLimits, CompositorBackdropPlan, CompositorSurfaceId, CompositorSurfaceInput,
    DEFAULT_BACKDROP_SCRATCH_SIZE_CLASS_PX, DEFAULT_MAX_BACKDROP_CUMULATIVE_FOOTPRINT_PIXELS,
    DEFAULT_MAX_BACKDROP_PASSES, DEFAULT_MAX_BACKDROP_REGIONS_PER_WINDOW,
    DEFAULT_MAX_BACKDROP_SAMPLING_MARGIN_PX, DEFAULT_MAX_BACKDROP_SCRATCH_BYTES,
    DEFAULT_MAX_BACKDROP_UNIFORM_BYTES, PlannedBackdropPass, ProtectedBackdropPolicy,
    ScopedBackdropRegion, SurfaceScanoutMode, TrustedBackdropShaderId, ValidatedWindowBackdrops,
    WindowBackdropMetadata, plan_compositor_backdrops,
};
pub use content_pool::*;
pub use draw_group::*;
pub use draw_placement::DrawPlacement;
pub use effect_capture_rect::effect_capture_rect;
pub use framework_shader::FrameworkShader;
pub use fx_hash::*;
pub use geometry::*;
pub use gradient_blur::*;
pub use hash_bits::HashBits;
pub use image::*;
pub use liquid_glass::*;
pub use liquid_loupe::*;
pub use liquid_widget_shaders::*;
pub use memory_headroom::MemoryHeadroom;
pub use opaque_resting_glass::*;
pub use path::*;
pub use path_fill::*;
pub use point::Point;
pub use pointer_icon::*;
pub use precompiled_shader::{
    PRECOMPILED_COMPILER_NAGA_MSL, PRECOMPILED_COMPILER_NAGA_SPV, PRECOMPILED_COMPILER_NAGA_WGSL,
    PRECOMPILED_TARGET_IOS_METAL, PRECOMPILED_TARGET_IOS_SIM_METAL, PRECOMPILED_TARGET_MACOS_METAL,
    PRECOMPILED_TARGET_VULKAN_SPIRV, PRECOMPILED_TARGET_WEB_WGSL, PrecompiledShader,
    PrecompiledStage, PrecompiledStageKey, PrecompiledStagePayload, PrecompiledWords,
};
pub use record::*;
pub use render_effect::*;
pub use render_hash::*;
pub use runtime_shader_source::{
    canonical_shader_overrides_hash, runtime_shader_overrides_hash, runtime_shader_source_hash,
};
pub use shader_warm_up::*;
pub use shadow::*;
pub use shape_records::*;
pub use slice_side::{SliceSide, slices_of};
pub use stroke::*;
pub use substrate_spec::*;
pub use text_primitive::{TextPrimitive, align_text_block};
pub use tile_mode::TileMode;
pub use transform::{FrontPolygon, ProjectiveTransform, WindowCoordinates};
pub use typography::*;
pub use unit::*;
pub use vector_path::*;

/// The types an application most often imports: geometry, color, brush, image, pointer icon, stroke
/// and unit types.
pub mod prelude {
    pub use crate::{
        brush::Brush,
        color::Color,
        geometry::{CornerRadii, EdgeInsets, Rect, RoundedCornerShape, Size},
        image::{
            ColorFilter, ExternalTexture, ImageBitmap, ImageBitmapError, ImagePixelFormat,
            ImageSampling,
        },
        point::Point,
        pointer_icon::{CursorIcon, CustomPointerIcon, PointerIcon, PointerIconError},
        stroke::{ArcGeometry, Stroke, StrokeCap, StrokeJoin},
        unit::{Dp, Sp},
        vector_path::{PathFillRule, SvgPathError, VectorPath},
    };
}
