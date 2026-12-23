use super::*;

#[test]
fn every_built_in_module_validates_for_webgpu() {
    for (name, source) in wgsl::MODULES {
        validate_wgsl_module(source).unwrap_or_else(|error| panic!("{name}: {error}"));
    }
}

use naga::ShaderStage;

use crate::gles_lowering::ParsedShader;

fn validate_wgsl_module(source: &str) -> Result<(), String> {
    ParsedShader::new(source).map(|_| ())
}

fn validate_glsl_portability(
    source: &str,
    entry_point: &str,
    shader_stage: ShaderStage,
) -> Result<(), String> {
    validate_glsl_portability_with_constants(
        source,
        entry_point,
        shader_stage,
        &naga::back::PipelineConstants::default(),
    )
}

fn validate_glsl_portability_with_constants(
    source: &str,
    entry_point: &str,
    shader_stage: ShaderStage,
    constants: &naga::back::PipelineConstants,
) -> Result<(), String> {
    ParsedShader::new(source)?
        .lower_to_gles(entry_point, shader_stage, constants)
        .map(|_| ())
}

#[test]
fn blur_shader_takes_one_guarded_call_per_kernel_pair() {
    let shader = wgsl::BLUR_WGSL;
    assert!(shader.contains(&format!(
        "pairs:array<vec4<f32>,{}>,",
        cranpose_render_common::geometry::BLUR_TAP_PAIRS
    )));
    for pair in 0..cranpose_render_common::geometry::BLUR_TAP_PAIRS {
        let call = format!(
            "if(pair_count > {pair}){{color=color+kernel_pair(frame,axis,blur.pairs[{pair}],{}.0);}}",
            2 * pair + 1
        );
        assert_eq!(shader.matches(&call).count(), 1, "pair {pair}");
    }
    assert_eq!(
        shader.matches("kernel_pair(frame,axis,blur.pairs[").count(),
        cranpose_render_common::geometry::BLUR_TAP_PAIRS
    );
}

#[test]
fn blur_shader_validates_for_webgl() {
    let shader = wgsl::BLUR_WGSL;
    assert!(validate_glsl_portability(shader, "fullscreen_vs", ShaderStage::Vertex).is_ok());
    for tile_mode in 0..4 {
        for block in [2, 4] {
            let constants = naga::back::PipelineConstants::from_iter([
                ("BLUR_TILE_MODE".into(), tile_mode as f64),
                ("BLUR_BLOCK".into(), block as f64),
            ]);
            for entry in [
                "blur_fs",
                "blur_downsample_fs",
                "blur_mean_fs",
                "blur_tail_fs",
            ] {
                validate_glsl_portability_with_constants(
                    shader,
                    entry,
                    ShaderStage::Fragment,
                    &constants,
                )
                .unwrap_or_else(|error| {
                    panic!("mode={tile_mode}, block={block}, {entry}: {error}")
                });
            }
        }
    }
}

#[test]
fn shape_shader_validates_for_webgpu_in_every_table_form() {
    if let Err(err) = validate_wgsl_module(SHADER) {
        panic!("shape.wgsl must validate for WebGPU: {err}");
    }
    if let Err(err) = validate_wgsl_module(&storage_shape_shader()) {
        panic!("shape.wgsl with storage tables must validate for WebGPU: {err}");
    }
    if let Err(err) = validate_wgsl_module(&filling_shape_shader()) {
        panic!("shape.wgsl with storage tables and the arc trig fill must validate: {err}");
    }
}

#[test]
fn shape_vertices_receive_every_record_field_from_its_column() {
    let module = naga::front::wgsl::parse_str(&storage_shape_shader()).unwrap();
    for entry_name in [
        "vs_record",
        "vs_record_solid",
        "vs_record_plain_fill",
        "vs_record_clipped_fill",
        "vs_record_rounded_fill",
        "vs_record_rounded_stroke",
        "vs_record_dithered_fill",
        "vs_record_slice",
        "vs_record_gradient_slice",
        "vs_record_rounded_slice",
        "vs_record_gradient_fill",
        "vs_record_interior",
    ] {
        let entry = module
            .entry_points
            .iter()
            .find(|entry| entry.name == entry_name)
            .unwrap();
        let argument = entry
            .function
            .arguments
            .iter()
            .find(|argument| argument.name.as_deref() == Some("input"))
            .expect("native vertices must receive the record through instance attributes");
        let naga::TypeInner::Struct { members, span } = &module.types[argument.ty].inner else {
            panic!("the instance input must be a shape record");
        };
        let layouts = crate::record_columns::record_vertex_layouts();
        assert_eq!(members.len(), 6);
        assert_eq!(
            layouts
                .iter()
                .map(|layout| layout.array_stride)
                .sum::<u64>(),
            u64::from(*span)
        );
        assert!(
            layouts
                .iter()
                .all(|layout| layout.step_mode == wgpu::VertexStepMode::Instance)
        );
        for (index, member) in members.iter().enumerate() {
            assert!(
                matches!(member.binding, Some(naga::Binding::Location { location, .. }) if location == index as u32)
            );
            let (layout, attribute) = layouts
                .iter()
                .find_map(|layout| {
                    layout
                        .attributes
                        .iter()
                        .find(|attribute| attribute.shader_location == index as u32)
                        .map(|attribute| (layout, attribute))
                })
                .expect("the field must have an instance attribute");
            assert!(attribute.offset + attribute.format.size() <= layout.array_stride);
            let format = match member.name.as_deref().unwrap() {
                "words" => wgpu::VertexFormat::Uint32x4,
                _ => wgpu::VertexFormat::Float32x4,
            };
            assert_eq!(attribute.format, format);
        }
    }
}

#[test]
fn shape_shader_validates_for_webgl() {
    for entry in [
        "vs_record",
        "vs_record_solid",
        "vs_record_dithered_fill",
        "vs_record_gradient_fill",
    ] {
        if let Err(err) = validate_glsl_portability(SHADER, entry, ShaderStage::Vertex) {
            panic!("shape.wgsl `{entry}` must lower to GLSL ES 300: {err}");
        }
    }
    for entry in [
        "fs_main",
        "fs_solid",
        "fs_dithered_fill",
        "fs_gradient_fill",
    ] {
        if let Err(err) = validate_glsl_portability(SHADER, entry, ShaderStage::Fragment) {
            panic!("shape.wgsl `{entry}` must lower to GLSL ES 300: {err}");
        }
    }
}

#[test]
fn dithering_solid_batches_validate_for_webgl() {
    let constants = naga::back::PipelineConstants::from_iter([
        ("SHAPE_SOLID".into(), 1.0),
        ("SHAPE_DITHER".into(), 1.0),
        ("SHAPE_KIND_FIXED".into(), 0.0),
    ]);
    for (entry, stage) in [
        ("vs_record_dithered_fill", ShaderStage::Vertex),
        ("fs_dithered_fill", ShaderStage::Fragment),
        ("vs_record_solid", ShaderStage::Vertex),
        ("fs_solid", ShaderStage::Fragment),
    ] {
        validate_glsl_portability_with_constants(SHADER, entry, stage, &constants)
            .unwrap_or_else(|error| panic!("{entry}: {error}"));
    }
}

const GLES_VARYING_VECTOR_FLOOR: usize = 15;

/// A fragment entry's input locations, in order, and whether it takes
/// `@builtin(position)`.
fn fragment_inputs(source: &str, entry_point: &str) -> (Vec<u32>, bool) {
    let module = naga::front::wgsl::parse_str(source).expect("shader must parse");
    let entry = module
        .entry_points
        .iter()
        .find(|entry| entry.name == entry_point)
        .unwrap_or_else(|| panic!("{entry_point} missing"));
    let mut locations = Vec::new();
    let mut position = false;
    let mut note = |binding: &Option<naga::Binding>| match binding {
        Some(naga::Binding::Location { location, .. }) => locations.push(*location),
        Some(naga::Binding::BuiltIn(naga::BuiltIn::Position { .. })) => position = true,
        _ => {}
    };
    for argument in &entry.function.arguments {
        match &module.types[argument.ty].inner {
            naga::TypeInner::Struct { members, .. } => {
                for member in members {
                    note(&member.binding);
                }
            }
            _ => note(&argument.binding),
        }
    }
    locations.sort_unstable();
    (locations, position)
}

fn fragment_input_locations(source: &str, entry_point: &str) -> Vec<u32> {
    fragment_inputs(source, entry_point).0
}

#[test]
fn shape_fragment_inputs_fit_the_gles_varying_floor() {
    for entry_point in [
        "fs_main",
        "fs_solid",
        "fs_clipped_fill",
        "fs_rounded_fill",
        "fs_rounded_stroke",
        "fs_plain_fill",
        "fs_dithered_fill",
        "fs_gradient_fill",
        "fs_rounded_slice",
    ] {
        let (locations, position) = fragment_inputs(SHADER, entry_point);
        // WebGL counts the fragment position a stage reads against the same
        // vectors (GLSL ES 1.00 appendix A.7), and ANGLE links no more.
        let vectors = locations.len() + usize::from(position);
        assert!(
            vectors <= GLES_VARYING_VECTOR_FLOOR,
            "{entry_point} takes {vectors} varying vectors (locations {locations:?}, \
             position {position}); WebGL 2 only guarantees {GLES_VARYING_VECTOR_FLOOR}"
        );
        let mut deduplicated = locations.clone();
        deduplicated.dedup();
        assert_eq!(deduplicated, locations, "{entry_point} reuses a location");
    }
    assert_eq!(
        fragment_input_locations(SHADER, "fs_solid").len(),
        7,
        "a solid batch carries the coverage vectors, a fill's interior inside its arc vector, \
         and nothing of the brush"
    );
    assert_eq!(
        fragment_input_locations(SHADER, "fs_clipped_fill").len(),
        4,
        "a clipped fill drawn flat carries its colour, rect, radii and clip"
    );
    assert_eq!(
        fragment_input_locations(SHADER, "fs_rounded_fill").len(),
        6,
        "a fill drawn flat under a rounded clip adds the clip's radius and the interior both \
         distance fields leave whole"
    );
    assert_eq!(
        fragment_input_locations(SHADER, "fs_rounded_stroke").len(),
        6,
        "a stroke drawn flat under a rounded clip carries the rounded fill's vectors, with its \
         hole in place of the interior and the clip's radius in its stroke vector"
    );
    assert_eq!(
        fragment_input_locations(SHADER, "fs_plain_fill").len(),
        3,
        "an unclipped fill drawn flat carries its colour, rect and radii"
    );
    assert_eq!(
        fragment_input_locations(SHADER, "fs_dithered_fill").len(),
        4,
        "a flat fill batch holding a gradient its vertices shade adds only the dither position"
    );
    assert_eq!(
        fragment_input_locations(SHADER, "fs_gradient_fill").len(),
        11,
        "a gradient fill batch derives its interior and carries no colour, stroke or arc vectors"
    );
}

#[test]
fn shape_shader_declares_the_record_layout_the_recorder_writes() {
    for needle in [
        "struct ShapeRecord{",
        "struct BrushRecord{",
        "struct GradientStop{",
        "struct Placement{",
        "fn sdf_arc_band(",
        "fn sdf_stroked_rounded_rect(",
        "fn vs_record(",
        "fn vs_record_solid(",
        "fn band_position(",
        "fn fs_solid(",
        "fn vs_record_gradient_fill(",
        "fn fs_gradient_fill(",
        "override BRUSH_KIND_FIXED: i32",
        "override SHAPE_TIER: u32",
    ] {
        assert!(
            SHADER.contains(needle),
            "shape.wgsl must declare `{needle}`"
        );
    }
}

#[test]
fn the_uniform_chunk_sizes_in_the_shader_match_the_run_store() {
    use crate::run_store::{BRUSH_CHUNK, PLACEMENT_CHUNK, STOP_CHUNK};
    for (uniform, _) in RUN_TABLE_DECLARATIONS {
        assert!(SHADER.contains(uniform), "missing `{uniform}`");
    }
    let words = |record: usize| record / size_of::<[f32; 4]>();
    let brush_words = BRUSH_CHUNK * words(size_of::<cranpose_ui_graphics::BrushRecord>());
    let stop_words = STOP_CHUNK * words(size_of::<cranpose_ui_graphics::GradientStopRecord>());
    assert!(SHADER.contains(&format!("array<vec4<u32>,{brush_words}>")));
    assert!(SHADER.contains(&format!("array<vec4<f32>,{stop_words}>")));
    let placement_words = PLACEMENT_CHUNK * words(size_of::<crate::run_store::PlacementData>());
    assert!(SHADER.contains(&format!("array<vec4<f32>,{placement_words}>")));
}

#[test]
fn storage_shaders_index_whole_placements() {
    let source = storage_shape_shader();
    assert!(source.contains("var<storage, read> placements: array<Placement>;"));
    assert!(source.contains("return placements[record.placement];"));
    assert!(!source.contains("placement_words"));
    assert!(!source.contains("fn placement_at("));
}

#[test]
fn shapes_glyphs_and_images_share_one_depth_step() {
    let step = "const DEPTH_STEP:f32=1.0/65535.0;";
    for (name, source) in [
        ("shape", SHADER),
        ("glyph", wgsl::GLYPH_ATLAS_WGSL),
        ("image", wgsl::IMAGE_WGSL),
    ] {
        assert!(
            source.contains(step),
            "the {name} shader must order its draws on the shapes' depth step"
        );
    }
}

// A feature the way the liquid glass shader gates one: its strength fixed
// through a small function by an override, scaled at run time, and tested
// beside a runtime condition in a short-circuit `&&` or `||`.
const GATED_FEATURE_WGSL: &str = r"
override FEATURE_OFF: bool = false;
@group(0) @binding(0) var<uniform> inputs: vec4<f32>;

fn fixed_or(value: f32, fixed: f32, is_fixed: bool) -> f32 {
    return select(value, fixed, is_fixed);
}

fn feature_color() -> vec4<f32> {
    return vec4<f32>(inputs.w, 0.5, 0.75, 1.0);
}

@fragment
fn and_gate() -> @location(0) vec4<f32> {
    let strength = fixed_or(inputs.x, 0.0, FEATURE_OFF) * inputs.y;
    var color = vec4<f32>(0.0);
    if inputs.z > 0.5 && strength > 0.0 {
        color = feature_color();
    }
    return color;
}

@fragment
fn or_gate() -> @location(0) vec4<f32> {
    let strength = fixed_or(inputs.x, 0.0, FEATURE_OFF) * inputs.y;
    var color = vec4<f32>(0.0);
    if inputs.z > 0.5 || strength > 0.0 {
        color = feature_color();
    }
    return color;
}
";

fn gated_feature_glsl(entry_point: &str, feature_off: bool) -> String {
    let constants = naga::back::PipelineConstants::from_iter([(
        "FEATURE_OFF".to_string(),
        f64::from(u8::from(feature_off)),
    )]);
    ParsedShader::new(GATED_FEATURE_WGSL)
        .and_then(|shader| shader.lower_to_gles(entry_point, ShaderStage::Fragment, &constants))
        .unwrap_or_else(|error| panic!("{entry_point}: {error}"))
}

#[test]
fn webgl_drops_the_code_of_a_feature_its_override_turns_off() {
    assert!(gated_feature_glsl("and_gate", false).contains("feature_color"));
    assert!(!gated_feature_glsl("and_gate", true).contains("feature_color"));
}

#[test]
fn webgl_keeps_a_branch_a_runtime_condition_can_still_take() {
    assert!(gated_feature_glsl("or_gate", true).contains("feature_color"));
}

#[test]
fn liquid_glass_validates_for_webgl_with_every_feature_off() {
    let source = cranpose_ui_graphics::LIQUID_GLASS_WGSL;
    let constants = naga::back::PipelineConstants::from_iter(
        source
            .lines()
            .filter_map(|line| line.strip_prefix("override "))
            .filter_map(|rest| rest.split(':').next())
            .filter(|name| name.ends_with("_OFF"))
            .map(|name| (name.to_string(), 1.0)),
    );
    assert!(
        constants.len() > 20,
        "{} feature overrides",
        constants.len()
    );
    validate_glsl_portability_with_constants(
        source,
        "effect_fs",
        ShaderStage::Fragment,
        &constants,
    )
    .unwrap();
}

#[test]
fn mesh_shaders_keep_invariant_on_vertex_outputs_and_off_gles_fragment_inputs() {
    let constants = naga::back::PipelineConstants::default();
    let surface = ParsedShader::new(wgsl::MESH_SURFACE_WGSL).expect("mesh_surface parses");
    for entry in ["mesh_surface_vs", "mesh_opaque_depth_vs"] {
        let glsl = surface
            .lower_to_gles(entry, ShaderStage::Vertex, &constants)
            .unwrap_or_else(|error| panic!("{entry}: {error}"));
        assert!(
            glsl.contains("invariant gl_Position;"),
            "{entry} must keep gl_Position invariant for equal-depth prepass:\n{glsl}"
        );
    }
    for entry in [
        "mesh_surface_fs",
        "mesh_portal_surface_fs",
        "mesh_surface_shadowed_fs",
        "mesh_surface_shadowed_soft_fs",
        "mesh_surface_shadowed_soft_masked_fs",
        "mesh_surface_soft_shadow_mask_fs",
        "mesh_glass_fs",
        "mesh_portal_glass_fs",
        "mesh_depth_fs",
        "mesh_opaque_depth_fs",
        "mesh_portal_depth_fs",
        "mesh_shadow_fs",
    ] {
        let glsl = surface
            .lower_to_gles(entry, ShaderStage::Fragment, &constants)
            .unwrap_or_else(|error| panic!("{entry}: {error}"));
        assert!(
            !glsl.contains("invariant "),
            "GLSL ES 3.00 rejects `invariant` in fragment stage `{entry}`:\n{glsl}"
        );
    }

    let shaded_source = format!(
        "{}\nfn shade(surface: ShadedSurface) -> vec4<f32> {{ return surface.color; }}\n",
        wgsl::MESH_SHADED_PRELUDE_WGSL
    );
    let shaded = ParsedShader::new(&shaded_source).expect("mesh_shaded parses");
    let shaded_vs = shaded
        .lower_to_gles("mesh_shaded_vs", ShaderStage::Vertex, &constants)
        .expect("mesh_shaded_vs lowers to GLES");
    assert!(
        shaded_vs.contains("invariant gl_Position;"),
        "mesh_shaded_vs must keep gl_Position invariant for equal-depth prepass:\n{shaded_vs}"
    );
    for entry in [
        "mesh_shaded_fs",
        "mesh_shaded_shadowed_fs",
        "mesh_shaded_shadowed_soft_fs",
        "mesh_shaded_shadowed_soft_masked_fs",
        "mesh_shaded_portal_fs",
    ] {
        let glsl = shaded
            .lower_to_gles(entry, ShaderStage::Fragment, &constants)
            .unwrap_or_else(|error| panic!("{entry}: {error}"));
        assert!(
            !glsl.contains("invariant "),
            "GLSL ES 3.00 rejects `invariant` in fragment stage `{entry}`:\n{glsl}"
        );
    }
}

#[test]
fn depth16_pass_order_depths_are_strictly_decreasing_and_distinct() {
    assert_eq!(
        crate::frame_graph::texture_format_bytes_per_pixel(crate::render::DEPTH_FORMAT),
        2,
        "interior depth buffer uses 16-bit depth"
    );
    let mut previous = f32::from(u16::MAX);
    for index in 0..65_534u32 {
        let depth = crate::render::pass_order_depth(index);
        let quantized = (depth.clamp(0.0, 1.0) * f32::from(u16::MAX)).round();
        assert!(
            quantized < previous,
            "pass_order_depth({index}) = {depth} quantized to {quantized}, not strictly below {previous}"
        );
        previous = quantized;
    }
    assert!(
        previous > 0.0,
        "65,534 pass ordinals stay strictly above 0.0 in Depth16Unorm"
    );
}
