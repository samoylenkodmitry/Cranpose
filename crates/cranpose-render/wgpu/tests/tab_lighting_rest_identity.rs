use cranpose_render_common::graph::{ProjectiveTransform, RenderNode};
use cranpose_ui_graphics::{GraphicsLayer, RenderEffect, RuntimeShader};

use crate::{
    shared_test_support, support,
    support::bar_scene::{BAR, HEIGHT, WIDTH},
};

/// The liquid tab bar's lighting shader, built the way the bar builds it:
/// position independent, with no uniform set.
fn lighting_shader() -> RuntimeShader {
    let mut shader = RuntimeShader::new(cranpose_ui_graphics::LIQUID_TAB_LIGHTING_WGSL);
    shader.set_position_independent(true);
    shader
}

/// The lighting composited over a page at zero glow must leave every byte
/// of the page as it was: the bar draws no lighting layer at rest on that
/// account, so this is what that omission is worth.
#[test]
fn tab_lighting_at_zero_glow_leaves_the_page_untouched() {
    let mut renderer = support::headless_renderer().expect("GPU required for the lighting probe");
    let page = support::striped_page(WIDTH, HEIGHT);
    let plain = support::capture_graph(
        &mut renderer,
        &support::page_graph(WIDTH, HEIGHT, page.clone()),
        WIDTH,
        HEIGHT,
    );
    let mut shader = lighting_shader();
    shader.set_float4(0, BAR.width, BAR.height, 30.0, 20.0);
    shader.set_float4(4, 0.0, 0.0, 46.5, 0.0);
    let mut lit_page = page;
    lit_page.push(RenderNode::Layer(Box::new(
        shared_test_support::layer_node(
            BAR,
            ProjectiveTransform::identity(),
            GraphicsLayer {
                backdrop_effect: Some(RenderEffect::runtime_shader(shader)),
                ..Default::default()
            },
            vec![],
        ),
    )));
    let lit = support::capture_graph_settled(
        &mut renderer,
        &support::page_graph(WIDTH, HEIGHT, lit_page),
        WIDTH,
        HEIGHT,
    );
    let stats = renderer.last_frame_stats().expect("frame statistics");
    assert!(stats.shader_pixels > 0, "the lighting must have drawn");
    if support::renders_copy_free() {
        let differing = support::differing_pixels(WIDTH, &plain.pixels, &lit.pixels);
        assert!(
            differing.is_empty(),
            "lighting at zero glow changed the page: {}",
            support::describe_differing(&differing)
        );
        return;
    }
    // Premultiplied SrcOver of `source * coverage` over `source` on 8-bit UNORM
    // targets can lose 1 LSB on antialiased rounded-corner pixels (`0 < coverage < 1`)
    // under fixed-point ROP blending (Vulkan/Mesa), while every full-coverage
    // interior pixel must stay byte-identical.
    let beyond_one = support::pixels_differing_beyond(WIDTH, &plain.pixels, &lit.pixels, 1);
    assert!(
        beyond_one.is_empty(),
        "lighting at zero glow changed the page by more than 1 LSB: {}",
        support::describe_differing(&beyond_one)
    );
    let radius = BAR.height * 0.5;
    let interior_diff: Vec<_> = support::differing_pixels(WIDTH, &plain.pixels, &lit.pixels)
        .into_iter()
        .filter(|&(x, y, _, _)| {
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            (BAR.x + radius..=BAR.x + BAR.width - radius).contains(&fx)
                && (BAR.y + 1.0..=BAR.y + BAR.height - 1.0).contains(&fy)
        })
        .collect();
    assert!(
        interior_diff.is_empty(),
        "lighting at zero glow changed full-coverage interior pixels: {}",
        support::describe_differing(&interior_diff)
    );
}
