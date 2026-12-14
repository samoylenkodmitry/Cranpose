use cranpose_render_common::graph::{ProjectiveTransform, RenderNode};
use cranpose_ui_graphics::{
    Color, GraphicsLayer, RUNTIME_SHADER_PRELUDE_WGSL, Rect, RenderEffect, RuntimeShader,
};

use crate::{shared_test_support, support};

#[test]
fn changing_cloned_overrides_replaces_the_pipeline_without_changing_the_original() {
    let mut renderer = support::headless_renderer().expect("GPU required for override pixel guard");
    let mut original = RuntimeShader::new(&format!(
        "{RUNTIME_SHADER_PRELUDE_WGSL}
         override RED: bool = false;
         override SCALE: f32 = 1.0;
         @fragment fn effect_fs(input: VertexOutput) -> @location(0) vec4<f32> {{
             return select(vec4<f32>(0.0, 0.0, SCALE, 1.0), vec4<f32>(SCALE, 0.0, 0.0, 1.0), RED);
         }}"
    ));
    original.set_override("RED", 0.0);
    original.set_override("SCALE", 1.0);
    let _ = original.overrides_hash();
    let mut raised = original.clone();
    raised.set_override("RED", 1.0);
    let _ = raised.overrides_hash();
    let mut cleared = raised.clone();
    assert!(cleared.clear_override("RED"));
    let mut lowered = raised.clone();
    lowered.set_override("RED", 0.0);
    let bounds = Rect {
        x: 0.0,
        y: 0.0,
        width: 32.0,
        height: 24.0,
    };
    for (shader, expected) in [
        (original.clone(), [0, 0, 255, 255]),
        (raised.clone(), [255, 0, 0, 255]),
        (cleared, [0, 0, 255, 255]),
        (lowered, [0, 0, 255, 255]),
        (raised, [255, 0, 0, 255]),
        (original, [0, 0, 255, 255]),
    ] {
        let layer = shared_test_support::layer_node(
            bounds,
            ProjectiveTransform::identity(),
            GraphicsLayer {
                render_effect: Some(RenderEffect::runtime_shader(shader)),
                ..Default::default()
            },
            vec![support::solid_rect(bounds, Color::WHITE)],
        );
        let frame = support::capture_graph_settled(
            &mut renderer,
            &support::page_graph(32, 24, vec![RenderNode::Layer(Box::new(layer))]),
            32,
            24,
        );
        assert_eq!(frame.pixels.len(), 32 * 24 * 4);
        assert!(
            frame
                .pixels
                .as_chunks::<4>()
                .0
                .iter()
                .all(|pixel| *pixel == expected),
            "cached pipeline must follow the current shader overrides: expected {expected:?}"
        );
    }
}

fn tint_shader_source() -> String {
    format!(
        "{RUNTIME_SHADER_PRELUDE_WGSL}
         override INVERT: bool = false;
         @fragment fn effect_fs(input: VertexOutput) -> @location(0) vec4<f32> {{
             let src = textureSample(input_texture, input_sampler, input.uv);
             let tint = u[0].x;
             let mixed = vec3<f32>(
                 src.r * tint,
                 src.g * (1.0 - tint * 0.5),
                 src.b * 0.25 + tint * 0.5,
             );
             let out_rgb = select(mixed, vec3<f32>(1.0) - mixed, INVERT);
             return vec4<f32>(out_rgb * src.a, src.a);
         }}"
    )
}

fn center_pixel(pixels: &[u8], width: u32, height: u32) -> [u8; 4] {
    let idx = ((height / 2) * width + (width / 2)) as usize * 4;
    [
        pixels[idx],
        pixels[idx + 1],
        pixels[idx + 2],
        pixels[idx + 3],
    ]
}

#[test]
fn animating_render_effect_uniforms_reuses_cached_layer_content_surface() {
    use std::{cell::RefCell, rc::Rc};

    use cranpose_app_shell::AppShell;
    use cranpose_core::{MutableState, location_key};
    use cranpose_ui::{
        Alignment, Modifier, TextStyle,
        widgets::{Box, BoxSpec, Text},
    };

    let Ok((_lock, renderer)) = support::headless_renderer_parts() else {
        return;
    };

    let width = 128u32;
    let height = 96u32;
    let mut base_shader = RuntimeShader::new(&tint_shader_source());
    base_shader.set_position_independent(true);

    let tint_holder: Rc<RefCell<Option<MutableState<f32>>>> = Rc::new(RefCell::new(None));
    let invert_holder: Rc<RefCell<Option<MutableState<bool>>>> = Rc::new(RefCell::new(None));
    let tint_for_app = Rc::clone(&tint_holder);
    let invert_for_app = Rc::clone(&invert_holder);
    let root_key = location_key(file!(), line!(), column!());
    let mut shell = AppShell::new(renderer, root_key, move || {
        let tint_state = cranpose_core::rememberMutableStateOf(|| 0.2_f32);
        let invert_state = cranpose_core::rememberMutableStateOf(|| false);
        *tint_for_app.borrow_mut() = Some(tint_state);
        *invert_for_app.borrow_mut() = Some(invert_state);

        let mut shader = base_shader.clone();
        shader.set_float(0, tint_state.get());
        if invert_state.get() {
            shader.set_override("INVERT", 1.0);
        }

        Box(
            Modifier::empty()
                .fill_max_size()
                .padding(8.0)
                .graphics_layer_value(GraphicsLayer {
                    render_effect: Some(RenderEffect::runtime_shader(shader)),
                    ..GraphicsLayer::default()
                })
                .background(Color::from_rgb_u8(220, 180, 90))
                .rounded_corners(10.0),
            BoxSpec::new().content_alignment(Alignment::CENTER),
            || {
                Text("Shader", Modifier::empty(), TextStyle::default());
            },
        );
    });
    shell.set_viewport(width as f32, height as f32);
    shell.set_buffer_size(width, height);
    shell.update();

    let tint_state = tint_holder
        .borrow()
        .as_ref()
        .copied()
        .expect("tint state captured");
    let invert_state = invert_holder
        .borrow()
        .as_ref()
        .copied()
        .expect("invert state captured");

    // Warm up and animate uniforms across consecutive frames.
    let mut steady_pixels = Vec::new();
    for frame_idx in 0u8..8 {
        let tint = 0.15 + f32::from(frame_idx) * 0.1;
        shell.debug_enter_app_context(|| tint_state.set(tint));
        let (stats, frame) = support::update_and_capture(&mut shell, width, height);
        if frame_idx >= 4 {
            assert!(
                stats.layer_cache_hits >= 1,
                "steady animated uniform frame {frame_idx} must reuse cached content texture (hits={}, isolated_renders={})",
                stats.layer_cache_hits,
                stats.isolated_layer_renders
            );
            assert_eq!(
                stats.isolated_layer_renders, 0,
                "steady animated uniform frame {frame_idx} must not re-render cached layer content"
            );
            steady_pixels.push(center_pixel(&frame.pixels, width, height));
        }
    }
    assert_ne!(
        steady_pixels.first(),
        steady_pixels.last(),
        "animating shader uniforms must update rendered output pixels while reusing cached content"
    );

    // Changing a shader override changes program identity and must update pixels.
    let before_invert = *steady_pixels.last().expect("steady pixel recorded");
    shell.debug_enter_app_context(|| invert_state.set(true));
    let (_, inverted_frame) = support::update_and_capture(&mut shell, width, height);
    let after_invert = center_pixel(&inverted_frame.pixels, width, height);
    assert_ne!(
        before_invert, after_invert,
        "changing shader override/program must update rendered output pixels"
    );
}
