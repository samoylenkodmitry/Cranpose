use cranpose_render_common::graph::{LayerNode, ProjectiveTransform, RenderNode};
use cranpose_shader_precompile::{PrecompileTarget, RuntimeShaderBundle};
use cranpose_ui_graphics::{
    Color, GraphicsLayer, RUNTIME_SHADER_PRELUDE_WGSL, Rect, RenderEffect, RuntimeShader,
};

use crate::{shared_test_support, support};

fn parity_scene(shader: RuntimeShader, width: u32, height: u32) -> LayerNode {
    let rect = Rect {
        x: 0.0,
        y: 0.0,
        width: width as f32,
        height: height as f32,
    };
    let child = shared_test_support::layer_node(
        rect,
        ProjectiveTransform::identity(),
        GraphicsLayer {
            render_effect: Some(RenderEffect::runtime_shader(shader)),
            ..Default::default()
        },
        vec![support::solid_rect(
            rect,
            Color::from_rgba_u8(24, 60, 140, 255),
        )],
    );
    support::page_graph(width, height, vec![RenderNode::Layer(Box::new(child))])
}

#[test]
fn precompiled_metallib_and_spirv_render_identical_pixels_to_wgsl() {
    let (width, height) = (40_u32, 28_u32);
    let mut renderer = support::headless_renderer().expect("GPU required for shader parity test");
    let Some(device) = renderer.try_device() else {
        return;
    };
    if !device
        .features()
        .contains(wgpu::Features::PASSTHROUGH_SHADERS)
    {
        return;
    }
    let target = if cfg!(target_os = "macos") {
        PrecompileTarget::MacOsMetal
    } else {
        PrecompileTarget::VulkanSpirV
    };
    let wgsl_a = format!(
        "{RUNTIME_SHADER_PRELUDE_WGSL}\n\
         fn helper(v: f32) -> f32 {{ return clamp(v * 0.6 + 0.2, 0.0, 1.0); }}\n\
         @fragment fn effect_fs(input: VertexOutput) -> @location(0) vec4<f32> {{\n\
             let s = textureSample(input_texture, input_sampler, input.uv);\n\
             return vec4<f32>(helper(input.uv.x) * u[0].x, s.g, s.b, 1.0);\n\
         }}\n"
    );
    let wgsl_b = format!(
        "{RUNTIME_SHADER_PRELUDE_WGSL}\n\
         fn helper(v: f32) -> f32 {{ return clamp(v * 0.4 + 0.3, 0.0, 1.0); }}\n\
         @fragment fn effect_fs(input: VertexOutput) -> @location(0) vec4<f32> {{\n\
             let s = textureSample(input_texture, input_sampler, input.uv);\n\
             return vec4<f32>(s.r, helper(input.uv.y) * u[0].x, s.b, 1.0);\n\
         }}\n"
    );
    let tmp = std::env::temp_dir().join(format!(
        "cranpose_precompiled_parity_{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&tmp);
    let mut bundle = RuntimeShaderBundle::new("parity_test").with_target(target);
    bundle.add("a", &wgsl_a).add("b", &wgsl_b);
    let compiled = bundle.compile_in_memory(&tmp).expect("precompile bundle");
    let _ = std::fs::remove_dir_all(&tmp);
    assert_eq!(compiled.len(), 2);

    for (wgsl, (_, hash, pre)) in [
        (&wgsl_a, compiled[0].clone()),
        (&wgsl_b, compiled[1].clone()),
    ] {
        let mut wgsl_shader = RuntimeShader::new(wgsl);
        wgsl_shader.set_float(0, 0.75);
        let wgsl_frame = support::capture_graph(
            &mut renderer,
            &parity_scene(wgsl_shader, width, height),
            width,
            height,
        );

        let mut pre_renderer = support::LockedRenderer::beside_locked()
            .expect("second GPU renderer for precompiled parity test");
        let mut pre_shader = RuntimeShader::from_precompiled(hash, pre);
        pre_shader.set_float(0, 0.75);
        let pre_frame = support::capture_graph(
            &mut pre_renderer,
            &parity_scene(pre_shader, width, height),
            width,
            height,
        );

        assert_eq!(
            wgsl_frame.pixels, pre_frame.pixels,
            "precompiled bytecode must match runtime WGSL pixels identically"
        );
    }
}
