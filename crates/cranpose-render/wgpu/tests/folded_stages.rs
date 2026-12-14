//! A pipeline built from its two stages specialized by their override
//! constants and folded draws what the same pipeline draws when the device
//! specializes its shared module: shapes of each kind, the blit of a layer
//! at half opacity and the projective blit of a turned one.

use cranpose_render_common::{
    graph::{DrawRunNode, LayerNode, PrimitivePhase, ProjectiveTransform, RenderNode},
    layer_transform::layer_transform_to_parent,
};
use cranpose_ui_graphics::{
    DrawScope, DrawScopeDefault, GraphicsLayer, ImageBitmap, Point, Rect, Size,
};

use crate::{
    shared_test_support,
    support::{self, SIZE, record_mixed_scene},
};

const NO_SHADER_FOLD: &str = "CRANPOSE_NO_SHADER_FOLD";

fn shapes() -> RenderNode {
    let mut recording = cranpose_ui_graphics::CommandRecording::default();
    let mut scope = DrawScopeDefault::new(Size::new(SIZE as f32, SIZE as f32), &mut recording);
    record_mixed_scene(&mut scope);
    RenderNode::DrawRun(DrawRunNode::new(
        PrimitivePhase::BeforeChildren,
        scope.into_primitives(),
    ))
}

/// The shapes on the page, again in a layer at half opacity, and again in
/// that layer turned about its centre.
fn scene() -> LayerNode {
    let bounds = Rect::from_size(Size::new(SIZE as f32, SIZE as f32));
    let faded = GraphicsLayer {
        alpha: 0.5,
        ..GraphicsLayer::default()
    };
    let turned = GraphicsLayer {
        alpha: 0.5,
        rotation_z: 12.0,
        ..GraphicsLayer::default()
    };
    let half = SIZE as f32 / 2.0;
    let turn = layer_transform_to_parent(bounds, Point::new(half, half), &turned);
    let layer = |graphics: GraphicsLayer, transform| {
        RenderNode::Layer(Box::new(shared_test_support::layer_node(
            bounds,
            transform,
            graphics,
            vec![shapes()],
        )))
    };
    support::page_graph(
        SIZE,
        SIZE,
        vec![
            shapes(),
            layer(faded, ProjectiveTransform::translation(0.0, 0.0)),
            layer(turned, turn),
        ],
    )
}

fn constant_free_scene() -> LayerNode {
    let mut recording = cranpose_ui_graphics::CommandRecording::default();
    let mut scope = DrawScopeDefault::new(Size::new(SIZE as f32, SIZE as f32), &mut recording);
    let rgba = (0_u8..=255)
        .flat_map(|i| {
            [
                i.wrapping_mul(13),
                i.wrapping_mul(29),
                i.wrapping_mul(53),
                220,
            ]
        })
        .collect();
    let image = ImageBitmap::from_rgba8(16, 16, rgba).expect("rgba test image");
    let mask = ImageBitmap::from_alpha8(16, 16, [24, 140, 232], (0..=255).collect())
        .expect("alpha mask test image");
    scope.draw_image_at(
        Rect::from_origin_size(Point::new(8.0, 8.0), Size::new(48.0, 48.0)),
        image,
        0.9,
        None,
    );
    scope.draw_image_at(
        Rect::from_origin_size(Point::new(64.0, 20.0), Size::new(48.0, 48.0)),
        mask,
        1.0,
        None,
    );
    support::page_graph(
        SIZE,
        SIZE,
        vec![RenderNode::DrawRun(DrawRunNode::new(
            PrimitivePhase::BeforeChildren,
            scope.into_primitives(),
        ))],
    )
}

fn assert_folded_matches_shared(build_scene: fn() -> LayerNode) {
    let _guard = support::gpu_test_lock();
    let Ok(device) = support::device::HeadlessDevice::request_without_features(
        wgpu::Backends::all(),
        wgpu::Limits::default(),
        "folded-stages-runtime-naga",
        wgpu::Features::PASSTHROUGH_SHADERS,
    ) else {
        return;
    };
    let before = cranpose_render_wgpu::shader_stages_folded();
    let flattened_before = cranpose_render_wgpu::shader_stages_flattened();
    let folded = {
        let mut renderer = support::LockedRenderer::on_device(&device);
        support::capture_graph(&mut renderer, &build_scene(), SIZE, SIZE).pixels
    };
    assert!(
        cranpose_render_wgpu::shader_stages_folded() > before,
        "the frame's pipelines took folded stages"
    );
    assert!(
        cranpose_render_wgpu::shader_stages_flattened() > flattened_before,
        "the frame's pipelines took flattened stages"
    );
    // Toggles are process-wide: the GPU lock keeps other tests from drawing
    // while this one is on.
    let shared = {
        let mut renderer = support::LockedRenderer::on_device(&device);
        cranpose_core::debug_toggles::set_debug_toggle(NO_SHADER_FOLD, Some("1"));
        let pixels = support::capture_graph(&mut renderer, &build_scene(), SIZE, SIZE).pixels;
        cranpose_core::debug_toggles::set_debug_toggle(NO_SHADER_FOLD, None);
        pixels
    };
    let differing = support::differing_pixels(SIZE, &folded, &shared);
    assert!(
        differing.is_empty(),
        "folded stages changed pixels: {}",
        support::describe_differing(&differing)
    );
}

#[test]
fn folded_stages_draw_what_stages_the_device_specializes_draw() {
    assert_folded_matches_shared(scene);
}

#[test]
fn constant_free_stages_fold_and_match_shared_module() {
    assert_folded_matches_shared(constant_free_scene);
}
