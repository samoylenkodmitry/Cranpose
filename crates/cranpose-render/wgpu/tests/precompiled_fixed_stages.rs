// Build-time precompiled fixed core shader stages (`.metallib` on Apple Metal,
// SPIR-V on Vulkan) must draw pixel-identically to runtime WGSL compilation
// across every fixed core pipeline (`IMAGE`, `GLYPH_ATLAS`, `RRECT_SHADOW`,
// `BLIT`, `PROJECTIVE_BLIT`, `BLUR`, and `OFFSET`) while avoiding runtime WGSL
// module fallbacks.

use cranpose_render_common::{
    graph::{DrawRunNode, LayerNode, PrimitivePhase, ProjectiveTransform, RenderNode},
    layer_transform::layer_transform_to_parent,
};
use cranpose_render_wgpu::{
    precompiled_stages::fixed_precompiled_modules_created, shader_coverage_stats,
};
use cranpose_ui_graphics::{
    Color, DrawScope, DrawScopeDefault, GraphicsLayer, ImageBitmap, LayerShape, Point, Rect,
    RenderEffect, RoundedCornerShape, Size, TileMode,
};

use crate::{
    shared_test_support,
    support::{self, SIZE, record_mixed_scene},
};

fn build_image_draw_node() -> RenderNode {
    let mut image_recording = cranpose_ui_graphics::CommandRecording::default();
    let mut image_scope =
        DrawScopeDefault::new(Size::new(SIZE as f32, SIZE as f32), &mut image_recording);
    let rgba = (0_u8..=255)
        .flat_map(|i| {
            [
                i.wrapping_mul(11),
                i.wrapping_mul(23),
                i.wrapping_mul(41),
                230,
            ]
        })
        .collect();
    let image = ImageBitmap::from_rgba8(16, 16, rgba).expect("rgba test image");
    let mask = ImageBitmap::from_alpha8(16, 16, [28, 132, 224], (0..=255).collect())
        .expect("alpha mask test image");
    image_scope.draw_image_at(
        Rect::from_origin_size(Point::new(8.0, 8.0), Size::new(40.0, 40.0)),
        image,
        0.95,
        None,
    );
    image_scope.draw_image_at(
        Rect::from_origin_size(Point::new(56.0, 8.0), Size::new(40.0, 40.0)),
        mask,
        1.0,
        None,
    );
    RenderNode::DrawRun(DrawRunNode::new(
        PrimitivePhase::BeforeChildren,
        image_scope.into_primitives(),
    ))
}

fn build_effect_layers(bounds: Rect) -> [RenderNode; 4] {
    let shadow_layer = RenderNode::Layer(Box::new(shared_test_support::layer_node(
        Rect::from_origin_size(Point::new(14.0, 56.0), Size::new(44.0, 32.0)),
        ProjectiveTransform::translation(0.0, 0.0),
        GraphicsLayer {
            shadow_elevation: 6.0,
            shape: LayerShape::Rounded(RoundedCornerShape::uniform(8.0)),
            ..GraphicsLayer::default()
        },
        vec![support::solid_rect(
            Rect::from_origin_size(Point::new(14.0, 56.0), Size::new(44.0, 32.0)),
            Color::from_rgb_u8(245, 246, 250),
        )],
    )));

    let blurred_layer = RenderNode::Layer(Box::new(shared_test_support::layer_node(
        Rect::from_origin_size(Point::new(66.0, 56.0), Size::new(46.0, 36.0)),
        ProjectiveTransform::translation(0.0, 0.0),
        GraphicsLayer {
            render_effect: Some(RenderEffect::blur_with_edge_treatment(6.0, TileMode::Clamp)),
            ..GraphicsLayer::default()
        },
        vec![support::solid_rect(
            Rect::from_origin_size(Point::new(72.0, 62.0), Size::new(34.0, 24.0)),
            Color::from_rgb_u8(220, 72, 92),
        )],
    )));

    let offset_layer = RenderNode::Layer(Box::new(shared_test_support::layer_node(
        Rect::from_origin_size(Point::new(12.0, 96.0), Size::new(40.0, 24.0)),
        ProjectiveTransform::translation(0.0, 0.0),
        GraphicsLayer {
            render_effect: Some(RenderEffect::offset(3.0, -2.0)),
            ..GraphicsLayer::default()
        },
        vec![support::solid_rect(
            Rect::from_origin_size(Point::new(16.0, 100.0), Size::new(28.0, 16.0)),
            Color::from_rgb_u8(60, 175, 110),
        )],
    )));

    let half = SIZE as f32 / 2.0;
    let turned_graphics = GraphicsLayer {
        alpha: 0.65,
        rotation_z: 14.0,
        ..GraphicsLayer::default()
    };
    let turn = layer_transform_to_parent(bounds, Point::new(half, half), &turned_graphics);
    let turned_layer = RenderNode::Layer(Box::new(shared_test_support::layer_node(
        bounds,
        turn,
        turned_graphics,
        vec![support::solid_rect(
            Rect::from_origin_size(Point::new(72.0, 92.0), Size::new(36.0, 22.0)),
            Color::from_rgb_u8(80, 120, 230),
        )],
    )));

    [shadow_layer, blurred_layer, offset_layer, turned_layer]
}

fn build_fixed_core_scene() -> LayerNode {
    let bounds = Rect::from_size(Size::new(SIZE as f32, SIZE as f32));
    let images_node = build_image_draw_node();

    let mut shape_recording = cranpose_ui_graphics::CommandRecording::default();
    let mut shape_scope =
        DrawScopeDefault::new(Size::new(SIZE as f32, SIZE as f32), &mut shape_recording);
    record_mixed_scene(&mut shape_scope);
    let shapes_node = RenderNode::DrawRun(DrawRunNode::new(
        PrimitivePhase::BeforeChildren,
        shape_scope.into_primitives(),
    ));

    let text_node = support::text_node(
        1,
        "Hello",
        Rect::from_origin_size(Point::new(8.0, 42.0), Size::new(96.0, 20.0)),
        14.0,
    );

    let [shadow_layer, blurred_layer, offset_layer, turned_layer] = build_effect_layers(bounds);
    support::page_graph(
        SIZE,
        SIZE,
        vec![
            shapes_node,
            images_node,
            text_node,
            shadow_layer,
            blurred_layer,
            offset_layer,
            turned_layer,
        ],
    )
}

#[test]
fn precompiled_fixed_core_stages_match_wgsl_and_avoid_wgsl_fallback() {
    let _guard = support::gpu_test_lock();
    let Ok(precompiled_device) = support::device::HeadlessDevice::request(
        wgpu::Backends::all(),
        wgpu::Limits::default(),
        "precompiled-fixed-stages",
    ) else {
        return;
    };
    let backend = precompiled_device.device().adapter_info().backend;
    let expects_precompiled = matches!(backend, wgpu::Backend::Vulkan | wgpu::Backend::Metal)
        && precompiled_device
            .device()
            .features()
            .contains(wgpu::Features::PASSTHROUGH_SHADERS);

    let Ok(wgsl_device) = support::device::HeadlessDevice::request_without_features(
        wgpu::Backends::all(),
        wgpu::Limits::default(),
        "wgsl-fixed-stages-reference",
        wgpu::Features::PASSTHROUGH_SHADERS,
    ) else {
        return;
    };

    let scene = build_fixed_core_scene();
    let fixed_precompiled_before = fixed_precompiled_modules_created();
    let fixed_wgsl_before = shader_coverage_stats().fixed_wgsl_modules;
    let precompiled_pixels = {
        let mut renderer = support::LockedRenderer::on_device(&precompiled_device);
        support::capture_graph(&mut renderer, &scene, SIZE, SIZE).pixels
    };
    let fixed_precompiled_after = fixed_precompiled_modules_created();
    let fixed_wgsl_after = shader_coverage_stats().fixed_wgsl_modules;

    if expects_precompiled {
        assert!(
            fixed_precompiled_after > fixed_precompiled_before,
            "expected precompiled fixed shader modules to load on {backend:?} (before={fixed_precompiled_before}, after={fixed_precompiled_after})"
        );
        assert_eq!(
            fixed_wgsl_after, fixed_wgsl_before,
            "covered fixed core shaders must not fall back to raw WGSL on {backend:?}"
        );
    }

    let wgsl_pixels = {
        let mut renderer = support::LockedRenderer::on_device(&wgsl_device);
        support::capture_graph(&mut renderer, &scene, SIZE, SIZE).pixels
    };
    let differing = support::differing_pixels(SIZE, &precompiled_pixels, &wgsl_pixels);
    assert!(
        differing.is_empty(),
        "precompiled fixed stages differed from runtime WGSL on {backend:?}: {}",
        support::describe_differing(&differing)
    );
}

// A first start queues the pipelines of glyphs, of the shapes' triangles and of
// instant draws ahead of its first frame. The device compiles stages from the
// build for all three and parses no WGSL.
#[test]
fn a_first_start_takes_its_first_pipelines_from_the_build() {
    let _guard = support::gpu_test_lock();
    let Ok(device) = support::device::HeadlessDevice::request(
        wgpu::Backends::all(),
        wgpu::Limits::default(),
        "precompiled-stand-ins",
    ) else {
        return;
    };
    let backend = device.device().adapter_info().backend;
    if !matches!(backend, wgpu::Backend::Vulkan | wgpu::Backend::Metal)
        || !device
            .device()
            .features()
            .contains(wgpu::Features::PASSTHROUGH_SHADERS)
    {
        return;
    }
    let before = fixed_precompiled_modules_created();
    let renderer = support::LockedRenderer::on_device_compiling_in_background(&device);
    support::wait_for_background_compiler_idle();
    drop(renderer);
    let loaded = fixed_precompiled_modules_created() - before;
    assert!(
        loaded >= 3,
        "glyphs, triangles and instant draws load a module of the build each: {loaded}"
    );
}
