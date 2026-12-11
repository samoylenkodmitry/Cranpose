use cranpose_app_shell::AppShell;
use cranpose_core::location_key;
use cranpose_liquid::{Glass, GlassDynamics, LiquidColors};
use cranpose_ui::{Box, BoxSpec, Color, Modifier};
use cranpose_ui_graphics::{Brush, GraphicsLayer, Rect, RenderEffect};

#[path = "support/liquid_scroll_scene.rs"]
mod liquid_scroll_scene;

use liquid_scroll_scene::{
    GlassUnderlay, KEYBOARD_BUDGET_BYTES, LiquidBackdrop, ScrollScene, create_rgba_target,
    run_scroll_scene,
};

use crate::support;

fn expand_inward_to_outward(effect: &RenderEffect) -> RenderEffect {
    match effect {
        RenderEffect::Shader { shader } => {
            let mut copy = (**shader).clone();
            let total = copy.input_padding();
            copy.set_inward_input_padding(0.0);
            copy.set_device_input_padding(0.0);
            copy.set_input_padding(total);
            RenderEffect::runtime_shader(copy)
        }
        RenderEffect::Chain { first, second } => {
            expand_inward_to_outward(first).then(expand_inward_to_outward(second))
        }
        other => other.clone(),
    }
}

#[test]
fn scrolled_liquid_cards_share_one_stage_and_reuse_unclipped_backdrops() {
    let Ok((_lock, renderer)) =
        support::headless_renderer_parts_with_display_format(wgpu::TextureFormat::Rgba8Unorm)
    else {
        return;
    };
    let sample = run_scroll_scene(
        renderer,
        ScrollScene::LiquidCards(LiquidBackdrop::Solid),
        6,
        11,
        |_, _, _| {},
    );
    assert!(
        sample.median_ms.is_finite(),
        "scroll benchmark sample must record a finite median frame time"
    );
    let stats = &sample.stats;
    assert_eq!(
        stats.stages, 1,
        "spaced LiquidCard sections must collapse into one backdrop stage: {stats:?}"
    );
    assert!(
        stats.blur_passes <= 1,
        "one batched stage must run at most one blur pass: {stats:?}"
    );
    assert!(
        stats.layer_cache_hits_by_kind[1] > 0,
        "unclipped cards must reuse cached backdrop inputs across scrolled frames: {stats:?}"
    );
    assert!(
        stats.pass_count <= 4,
        "solid LiquidCard scroll must stay at or below four render passes: {stats:?}"
    );
}

#[test]
fn scrolled_liquid_cards_with_edge_effect_batch_into_two_stages() {
    let Ok((_lock, renderer)) =
        support::headless_renderer_parts_with_display_format(wgpu::TextureFormat::Rgba8Unorm)
    else {
        return;
    };
    let sample = run_scroll_scene(
        renderer,
        ScrollScene::LiquidCards(LiquidBackdrop::AuroraWithEdge),
        6,
        11,
        |_, _, _| {},
    );
    assert!(
        sample.median_ms.is_finite(),
        "scroll benchmark sample must record a finite median frame time"
    );
    let stats = &sample.stats;
    assert_eq!(
        stats.stages, 2,
        "cards and the top scroll edge effect must resolve in two stages: {stats:?}"
    );
    assert!(
        stats.pass_count <= 5,
        "aurora LiquidCard scroll with edge effect must stay at or below five passes: {stats:?}"
    );
}

#[test]
fn unanchored_identical_glass_shadows_share_cache_under_tight_budget() {
    let Ok((_lock, renderer)) =
        support::headless_renderer_parts_with_display_format(wgpu::TextureFormat::Rgba8Unorm)
    else {
        return;
    };
    let sample = run_scroll_scene(
        renderer,
        ScrollScene::Snippets {
            underlay: GlassUnderlay::ThirtyKeys,
            alpha_u8: 250,
            budget_bytes: Some(KEYBOARD_BUDGET_BYTES),
        },
        6,
        11,
        |_, _, _| {},
    );
    assert!(
        sample.median_ms.is_finite(),
        "scroll benchmark sample must record a finite median frame time"
    );
    let stats = &sample.stats;
    assert_eq!(
        stats.shadow_shape_cache_misses, 0,
        "identical unanchored glass shadows must stay cached under the 14 MiB budget: {stats:?}"
    );
    assert!(
        stats.shadow_surface_bytes <= 2 * 1024 * 1024,
        "shared glass key shadows must fit well under 2 MiB: {stats:?}"
    );
    assert_eq!(
        stats.offscreen_news, 0,
        "scrolling over cached glass keys must allocate no new offscreen targets: {stats:?}"
    );
    assert!(
        stats.pass_count <= 2,
        "cached translucent overlay scroll must stay at or below two passes: {stats:?}"
    );
}

#[test]
fn opaque_full_cover_skips_occluded_backdrops_and_shadows() {
    let Ok((_lock, covered_renderer)) =
        support::headless_renderer_parts_with_display_format(wgpu::TextureFormat::Rgba8Unorm)
    else {
        return;
    };
    let mut covered_pixels = Vec::new();
    let covered = run_scroll_scene(
        covered_renderer,
        ScrollScene::Snippets {
            underlay: GlassUnderlay::ThirtyKeys,
            alpha_u8: 255,
            budget_bytes: Some(KEYBOARD_BUDGET_BYTES),
        },
        6,
        11,
        |device, queue, texture| {
            covered_pixels = support::read_texture(device, queue, texture);
        },
    );
    assert_eq!(
        covered.stats.stages, 0,
        "an opaque full cover must skip occluded backdrop stages: {:?}",
        covered.stats
    );
    assert_eq!(
        covered.stats.shadow_shape_cache_hits + covered.stats.shadow_shape_cache_misses,
        0,
        "an opaque full cover must skip occluded shadows: {:?}",
        covered.stats
    );
    drop(_lock);
    let (_lock, bare_renderer) =
        support::headless_renderer_parts_with_display_format(wgpu::TextureFormat::Rgba8Unorm)
            .expect("second headless renderer");
    let mut bare_pixels = Vec::new();
    let _bare = run_scroll_scene(
        bare_renderer,
        ScrollScene::Snippets {
            underlay: GlassUnderlay::None,
            alpha_u8: 255,
            budget_bytes: Some(KEYBOARD_BUDGET_BYTES),
        },
        6,
        11,
        |device, queue, texture| {
            bare_pixels = support::read_texture(device, queue, texture);
        },
    );
    assert_eq!(
        covered_pixels, bare_pixels,
        "skipping occluded content beneath an opaque cover must preserve output bytes"
    );
}

fn render_clipped_card(backdrop: RenderEffect) -> Vec<u8> {
    let (_lock, renderer) =
        support::headless_renderer_parts_with_display_format(wgpu::TextureFormat::Rgba8Unorm)
            .expect("headless renderer");
    let device = renderer.try_device().expect("renderer device").clone();
    let queue = renderer
        .try_queue_for_tests()
        .expect("renderer queue")
        .clone();
    let (width, height) = (360_u32, 384_u32);
    let (texture, view) = create_rgba_target(&device, "clipped card target", width, height);
    let mut shell = AppShell::new_with_size_and_density(
        renderer,
        location_key(file!(), line!(), column!()),
        move || {
            let effect = backdrop.clone();
            Box(
                Modifier::empty()
                    .size_points(120.0, 128.0)
                    .draw_behind(|scope| {
                        for index in 0..16_u32 {
                            let color = if index % 2 == 0 {
                                Color::rgba(0.95, 0.20, 0.20, 1.0)
                            } else {
                                Color::rgba(0.15, 0.45, 0.95, 1.0)
                            };
                            scope.draw_rect_at(
                                Rect {
                                    x: 0.0,
                                    y: (index * 8) as f32,
                                    width: 120.0,
                                    height: 8.0,
                                },
                                Brush::solid(color),
                            );
                        }
                    }),
                BoxSpec::default(),
                move || {
                    let effect = effect.clone();
                    Box(
                        Modifier::empty()
                            .offset(10.0, 88.0)
                            .size_points(100.0, 12.0)
                            .clip_to_bounds(),
                        BoxSpec::default(),
                        move || {
                            let effect = effect.clone();
                            Box(
                                Modifier::empty()
                                    .offset(0.0, -68.0)
                                    .size_points(100.0, 80.0)
                                    .graphics_layer(move || GraphicsLayer {
                                        backdrop_effect: Some(effect.clone()),
                                        clip: true,
                                        ..Default::default()
                                    }),
                                BoxSpec::default(),
                                || {},
                            );
                        },
                    );
                },
            );
        },
        (width, height),
        (120.0, 128.0),
        3.0,
    );
    shell.update();
    support::draw_settled(shell.renderer(), |renderer| {
        renderer.render_cleared_image_for_tests(&texture, &view)
    })
    .expect("clipped card render succeeds");
    let _poll = device.poll(wgpu::PollType::wait_indefinitely());
    support::read_texture(&device, &queue, &texture)
}

#[test]
fn clipped_surface_refraction_card_matches_outward_padding() {
    if support::headless_renderer_parts_with_display_format(wgpu::TextureFormat::Rgba8Unorm)
        .is_err()
    {
        return;
    }
    let colors = LiquidColors::light(Color::rgba(0.0, 0.48, 1.0, 1.0));
    let effect = Glass::regular()
        .blur_radius(0.0)
        .surface_refraction(31.0)
        .refraction_depth_dp(15.5)
        .backdrop_effect(&colors, 3.0, GlassDynamics::default());
    let reference = expand_inward_to_outward(&effect);
    let actual = render_clipped_card(effect);
    let expected = render_clipped_card(reference);
    assert_eq!(
        support::max_channel_delta(&actual, &expected),
        0,
        "clipped surface refraction must keep its full inward sample domain"
    );
}
