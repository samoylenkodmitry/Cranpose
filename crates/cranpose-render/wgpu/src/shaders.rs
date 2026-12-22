use std::borrow::Cow;

use cranpose_ui_graphics::framework_shaders as wgsl;
pub(crate) use wgsl::SHAPE_WGSL as SHADER;

use crate::shared_shader::ShaderCode;

// A built-in module's code, with its GLSL templates where the build script
// wrote them and its static WGSL hash for build-time precompiled lookup.
macro_rules! built_in {
    ($($name:ident = $wgsl:ident;)+) => {$(
        #[cfg(all(target_arch = "wasm32", feature = "gl-templates"))]
        pub(crate) const $name: ShaderCode = ShaderCode::built_in(
            || Cow::Borrowed(wgsl::$wgsl),
            cranpose_ui_graphics::runtime_shader_source_hash(wgsl::$wgsl),
            crate::shared_shader::BuiltIn {
                name: stringify!($name),
                glsl: crate::gl_templates::$name,
            },
        );
        #[cfg(not(all(target_arch = "wasm32", feature = "gl-templates")))]
        pub(crate) const $name: ShaderCode = ShaderCode::static_wgsl(
            || Cow::Borrowed(wgsl::$wgsl),
            cranpose_ui_graphics::runtime_shader_source_hash(wgsl::$wgsl),
        );
    )+};
}

built_in! {
    SHAPE = SHAPE_WGSL;
    IMAGE = IMAGE_WGSL;
    GLYPH_ATLAS = GLYPH_ATLAS_WGSL;
    RRECT_SHADOW = RRECT_SHADOW_WGSL;
    BLUR = BLUR_WGSL;
    LIQUID_GLASS_INTERIOR = LIQUID_GLASS_INTERIOR_WGSL;
    OFFSET = OFFSET_WGSL;
    BLIT = BLIT_WGSL;
    PROJECTIVE_BLIT = PROJECTIVE_BLIT_WGSL;
    OUTPUT_CONVERSION = OUTPUT_CONVERSION_WGSL;
    MESH_SURFACE = MESH_SURFACE_WGSL;
    MESH_FALLBACK = MESH_FALLBACK_WGSL;
    EXTERNAL_FRAME_ENCODE = EXTERNAL_FRAME_ENCODE_WGSL;
}

#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
built_in! {
    PRE_CLEAR = PRE_CLEAR_WGSL;
    VIDEO_BLIT = VIDEO_BLIT_WGSL;
}

/// A shader by which `cranpose` writes a picture into a texture of its own. In
/// a page it comes with its GLSL, so it needs no WGSL compiler there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PictureShader {
    /// Encodes a frame that an sRGB texture decoded: entry points `cover` and
    /// `encode`.
    ExternalFrameEncode,
    /// Crops and turns the picture of a browser's video: entry points `cover`
    /// and `blit`.
    #[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
    VideoBlit,
}

impl PictureShader {
    /// The shader's module on `device`.
    pub fn module(self, device: &wgpu::Device, label: &str) -> wgpu::ShaderModule {
        let code = match self {
            Self::ExternalFrameEncode => EXTERNAL_FRAME_ENCODE,
            #[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
            Self::VideoBlit => VIDEO_BLIT,
        };
        code.device_module(device, label)
    }
}

pub(crate) const RUN_TABLE_DECLARATIONS: [(&str, &str); 4] = [
    (
        "var<uniform> brush_words:array<vec4<u32>,768>;",
        "var<storage, read> brush_words: array<vec4<u32>>;",
    ),
    (
        "var<uniform> gradient_stop_words:array<vec4<f32>,512>;",
        "var<storage, read> gradient_stop_words: array<vec4<f32>>;",
    ),
    (
        "var<uniform> placement_words:array<vec4<f32>,640>;",
        "var<storage, read> placements: array<Placement>;",
    ),
    (
        "return placement_at(record.placement);",
        "return placements[record.placement];",
    ),
];

// The function that reads a placement from the uniform table's words. A
// storage table holds whole placements, which its records index as they did
// before the uniform table went to words, so native shaders keep their code.
const UNIFORM_PLACEMENT_READER: &str = "fn placement_at(index:u32)-> Placement{";

pub(crate) fn storage_shape_shader() -> String {
    let mut source = without_function(SHADER, UNIFORM_PLACEMENT_READER);
    for (uniform, storage) in RUN_TABLE_DECLARATIONS {
        assert!(
            source.contains(uniform),
            "shape.wgsl must declare `{uniform}`"
        );
        source = source.replace(uniform, storage);
    }
    source
}

// `source` without the function that starts with `signature`, through the
// first line after it that closes a function.
fn without_function(source: &str, signature: &str) -> String {
    let (before, function) = source
        .split_once(signature)
        .unwrap_or_else(|| panic!("shape.wgsl must define `{signature}`"));
    let (_, after) = function
        .split_once("\n}\n")
        .expect("a WGSL function ends in a closing brace on its own line");
    [before, after].concat()
}

pub(crate) fn filling_shape_shader() -> String {
    let mut source = storage_shape_shader();
    source.push_str(cranpose_ui_graphics::framework_shaders::ARC_TRIG_FILL_WGSL);
    source
}

#[cfg(test)]
#[path = "tests/shaders_tests.rs"]
mod tests;
