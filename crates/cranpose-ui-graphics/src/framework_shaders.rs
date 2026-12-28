//! WGSL sources for the framework's rendering pipelines.
//!
//! They live in this pure data crate, packaged with a crate every renderer
//! already depends on. The build script embeds them without their comments.

/// Batched shape shader, with its tables in uniform buffers.
pub static SHAPE_WGSL: &str = fixed_module_wgsl!("shape.wgsl");
/// The pipeline constants of [`SHAPE_WGSL`] that have one value on WebGL, with
/// that value in WGSL. WebGL has no storage buffers. A frame's records all come
/// from the arena there, a band is no strip and no pass fills the trig of arcs.
pub static WEBGL_CONSTANTS: [(&str, &str); 4] = [
    ("SHAPE_TIER", "TIER_ARENA"),
    ("SHAPE_BANDS", "false"),
    ("DRAWS_BANDS", "false"),
    ("SHAPE_TRIG_FILLED", "false"),
];
// The arc trig fill's compute stage.
static ARC_TRIG_FILL_WGSL: &str = fixed_part_wgsl!("arc_trig_fill.wgsl");
/// [`SHAPE_WGSL`] for a device whose shaders read storage buffers. Its tables
/// have no fixed length.
pub fn storage_shape_wgsl() -> String {
    crate::shape_tables::with_storage_tables(SHAPE_WGSL)
}
/// [`storage_shape_wgsl`] with the compute stage that fills the arcs' table.
pub fn filling_shape_wgsl() -> String {
    [storage_shape_wgsl().as_str(), ARC_TRIG_FILL_WGSL].concat()
}
/// The image shader, with the rounded-rect distance its rounded clip takes.
pub static IMAGE_WGSL: &str = fixed_module_wgsl!("sdf_rounded_rect_fn.wgsl", "image.wgsl");
static INSTANT_FS_WGSL: &str = fixed_part_wgsl!("instant_fs.wgsl");
/// Textured triangles, which stand in for the images, shadows, turned texts and
/// layers whose pipeline has not compiled yet: the image shader and one more
/// fragment stage.
pub fn instant_wgsl() -> String {
    [IMAGE_WGSL, INSTANT_FS_WGSL].concat()
}
/// The hash of [`instant_wgsl`], which [`crate::runtime_shader_source_hash`] gives.
pub const INSTANT_WGSL_HASH: u64 =
    fixed_module_hash!("sdf_rounded_rect_fn.wgsl", "image.wgsl", "instant_fs.wgsl");
/// Draws text glyphs from the glyph atlas texture.
pub static GLYPH_ATLAS_WGSL: &str = fixed_module_wgsl!("glyph_atlas.wgsl");
/// Elevation shadows drawn straight into a pass: Skia's round rect shadow
/// at each pixel.
pub static RRECT_SHADOW_WGSL: &str = fixed_module_wgsl!("rrect_shadow.wgsl");

/// Fullscreen-triangle vertex stage shared by the post-process shaders.
pub static FULLSCREEN_QUAD_VS_WGSL: &str = fixed_module_wgsl!("fullscreen_quad_vs.wgsl");

/// One separable blur pass. Its uniform table holds `BLUR_TAP_PAIRS` pairs.
pub static BLUR_WGSL: &str = fixed_module_wgsl!("fullscreen_quad_vs.wgsl", "blur_fs.wgsl");
/// Fast fragment path for the unrefracted flat face inside a liquid-glass rect.
pub static LIQUID_GLASS_INTERIOR_WGSL: &str = runtime_shader_wgsl!("liquid_glass_interior.wgsl");
/// Shifts a layer by an offset in physical pixels, leaving the vacated area transparent.
pub static OFFSET_WGSL: &str = fixed_module_wgsl!("fullscreen_quad_vs.wgsl", "offset_fs.wgsl");
/// Composites a layer, with the rounded-rect distance of its clip and the
/// box-filtered sampling of a scaled source.
pub static BLIT_WGSL: &str = fixed_module_wgsl!(
    "fullscreen_quad_vs.wgsl",
    "sdf_rounded_rect_fn.wgsl",
    "blit_fs.wgsl",
    "composite_sample_fn.wgsl",
    "blit_fs_main.wgsl"
);
/// Composites layers texel for texel, many of one texture in one draw.
pub static TEXEL_BLIT_WGSL: &str =
    fixed_module_wgsl!("sdf_rounded_rect_fn.wgsl", "texel_blit.wgsl");
/// Composites a layer under a projective (perspective) transform.
pub static PROJECTIVE_BLIT_WGSL: &str = fixed_module_wgsl!(
    "projective_blit_fs.wgsl",
    "composite_sample_fn.wgsl",
    "projective_blit_main.wgsl"
);
/// Rounds a frame to 8-bit color for an output that stores more.
pub static OUTPUT_CONVERSION_WGSL: &str = fixed_module_wgsl!("output_conversion.wgsl");
/// Draws a composable's surface on a mesh in a 3D scene, depth tested.
pub static MESH_SURFACE_WGSL: &str = fixed_module_wgsl!("mesh_common.wgsl", "mesh_surface.wgsl");
/// The framework's part of a volume's shader, which the app's `volume`
/// function follows: see [`crate::space::Volume`].
pub static MESH_VOLUME_PRELUDE_WGSL: &str = static_framework_wgsl!("mesh_volume.wgsl");
/// The framework's part of a shaded surface's shader, which the app's
/// `shade` function follows: see [`crate::space::Shaded`].
pub static MESH_SHADED_PRELUDE_WGSL: &str =
    static_framework_wgsl!("mesh_common.wgsl", "mesh_shaded.wgsl");

/// Triangles of position and colour, which stand in for the shapes whose
/// pipeline has not compiled yet.
pub static MESH_FALLBACK_WGSL: &str = fixed_module_wgsl!("mesh_fallback.wgsl");
/// Fills rectangles of a cleared pass with the clear's colour, on a driver whose
/// fast clear leaves stale pixels.
pub static PRE_CLEAR_WGSL: &str = fixed_module_wgsl!("pre_clear.wgsl");
/// Writes a frame read from an sRGB texture into a texture without the sRGB
/// conversion.
pub static EXTERNAL_FRAME_ENCODE_WGSL: &str = fixed_module_wgsl!("external_frame_encode.wgsl");
/// Crops and turns a browser's video picture.
pub static VIDEO_BLIT_WGSL: &str = fixed_module_wgsl!("video_blit.wgsl");

/// Each module the renderer builds pipelines from on every backend, by name: the
/// shaders a WebGL page gets as GLSL templates written at build time.
pub const MODULES: [(&str, &str); 15] = [
    ("SHAPE", SHAPE_WGSL),
    ("IMAGE", IMAGE_WGSL),
    ("GLYPH_ATLAS", GLYPH_ATLAS_WGSL),
    ("RRECT_SHADOW", RRECT_SHADOW_WGSL),
    ("BLUR", BLUR_WGSL),
    ("LIQUID_GLASS_INTERIOR", LIQUID_GLASS_INTERIOR_WGSL),
    ("OFFSET", OFFSET_WGSL),
    ("BLIT", BLIT_WGSL),
    ("PROJECTIVE_BLIT", PROJECTIVE_BLIT_WGSL),
    ("OUTPUT_CONVERSION", OUTPUT_CONVERSION_WGSL),
    ("MESH_SURFACE", MESH_SURFACE_WGSL),
    ("MESH_FALLBACK", MESH_FALLBACK_WGSL),
    ("PRE_CLEAR", PRE_CLEAR_WGSL),
    ("EXTERNAL_FRAME_ENCODE", EXTERNAL_FRAME_ENCODE_WGSL),
    ("VIDEO_BLIT", VIDEO_BLIT_WGSL),
];

/// Each module of the renderer that WebGL draws nothing with, by name.
pub const MODULES_WITHOUT_WEBGL: [(&str, &str); 1] = [("TEXEL_BLIT", TEXEL_BLIT_WGSL)];

/// RuntimeShader source for GPU text brush effects (gradient/stroked text).
pub static GPU_TEXT_BRUSH_EFFECT_WGSL: &str =
    runtime_shader_wgsl!("runtime_shader_region.wgsl", "gpu_text_brush_effect.wgsl");

macro_rules! define_runtime_modules {
    ($(($name:literal, $wgsl:expr, [$($file:literal),+ $(,)?])),+ $(,)?) => {
        /// Each built-in runtime shader module, by stable name: used on WebGL to
        /// precompile build-time GLSL templates and exact first-screen GLSL without
        /// running naga on the page.
        pub const RUNTIME_MODULES: [(&str, &str); 10] = [
            $(($name, $wgsl)),+
        ];

        /// Compile-time `(name, FNV-1a-64 hash, byte length)` identities of every
        /// built-in runtime shader module, evaluated without referencing any WGSL
        /// bytes in `.rodata`.
        pub const RUNTIME_MODULE_IDENTITIES: [(&str, u64, usize); 10] = [
            $({
                let (hash, len) = runtime_shader_identity!($($file),+);
                ($name, hash, len)
            }),+
        ];
    };
}

define_runtime_modules!(
    (
        "LIQUID_GLASS",
        crate::LIQUID_GLASS_WGSL,
        ["glass_geometry.wgsl", "liquid_glass.wgsl"]
    ),
    (
        "GRADIENT_BLUR",
        crate::GRADIENT_BLUR_WGSL,
        ["gradient_blur.wgsl"]
    ),
    (
        "GRADIENT_CUT_MASK",
        crate::GRADIENT_CUT_MASK_WGSL,
        ["runtime_shader_region.wgsl", "gradient_cut_mask.wgsl"]
    ),
    (
        "ROUNDED_ALPHA_MASK",
        crate::ROUNDED_ALPHA_MASK_WGSL,
        ["runtime_shader_region.wgsl", "rounded_alpha_mask.wgsl"]
    ),
    (
        "GRADIENT_FADE_DST_OUT",
        crate::GRADIENT_FADE_DST_OUT_WGSL,
        ["runtime_shader_region.wgsl", "gradient_fade_dst_out.wgsl"]
    ),
    (
        "LIQUID_VIBRANCY",
        crate::LIQUID_VIBRANCY_WGSL,
        [
            "runtime_shader_region.wgsl",
            "glass_geometry.wgsl",
            "liquid_vibrancy.wgsl"
        ]
    ),
    (
        "LIQUID_TAB_LIGHTING",
        crate::LIQUID_TAB_LIGHTING_WGSL,
        [
            "runtime_shader_region.wgsl",
            "glass_geometry.wgsl",
            "liquid_tab_lighting.wgsl"
        ]
    ),
    (
        "LIQUID_CONTROL_CONTENT",
        crate::LIQUID_CONTROL_CONTENT_WGSL,
        [
            "runtime_shader_region.wgsl",
            "glass_geometry.wgsl",
            "liquid_control_content.wgsl"
        ]
    ),
    (
        "LIQUID_FLOATING_LIGHTING",
        crate::LIQUID_FLOATING_LIGHTING_WGSL,
        [
            "runtime_shader_region.wgsl",
            "glass_geometry.wgsl",
            "liquid_floating_lighting.wgsl"
        ]
    ),
    (
        "GPU_TEXT_BRUSH_EFFECT",
        GPU_TEXT_BRUSH_EFFECT_WGSL,
        ["runtime_shader_region.wgsl", "gpu_text_brush_effect.wgsl"]
    ),
);

const fn bytes_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut index = 0;
    while index < a.len() {
        if a[index] != b[index] {
            return false;
        }
        index += 1;
    }
    true
}

/// Returns the compile-time `(FNV-1a-64 hash, byte length)` identity of the
/// built-in runtime shader module named `name`.
pub const fn runtime_module_identity(name: &str) -> (u64, usize) {
    let target = name.as_bytes();
    let mut index = 0;
    while index < RUNTIME_MODULE_IDENTITIES.len() {
        let (entry_name, hash, len) = RUNTIME_MODULE_IDENTITIES[index];
        if bytes_eq(entry_name.as_bytes(), target) {
            return (hash, len);
        }
        index += 1;
    }
    panic!("unknown built-in runtime shader module")
}

/// Returns the stable built-in runtime module name matching `source_hash` (and
/// `source_len` when provided).
pub const fn runtime_module_name(
    source_hash: u64,
    source_len: Option<usize>,
) -> Option<&'static str> {
    let mut index = 0;
    while index < RUNTIME_MODULE_IDENTITIES.len() {
        let (name, hash, len) = RUNTIME_MODULE_IDENTITIES[index];
        let len_matches = match source_len {
            Some(expected) => len == expected,
            None => true,
        };
        if hash == source_hash && len_matches {
            return Some(name);
        }
        index += 1;
    }
    None
}

/// Changes whenever any framework WGSL file does, and with nothing else, so a
/// cache of what a driver compiled from these shaders can tell its blob was
/// filled by other ones.
pub const SOURCES_KEY: u64 = include!(concat!(env!("OUT_DIR"), "/framework_shaders_key.rs"));
