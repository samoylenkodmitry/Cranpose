use cranpose_app_shell::AppShell;
use cranpose_core::location_key;
use cranpose_liquid::{
    Glass, GlassDynamics, GlassSurface, LiquidCard, LiquidColors, LiquidTheme, LiquidThemeSpec,
    SchemeMode,
};
use cranpose_render_wgpu::GpuMemoryBudget;
use cranpose_ui::{Box, BoxSpec, Color, Modifier, Text, TextStyle};
use cranpose_ui_graphics::{Brush, GraphicsLayer, Rect, RenderEffect};

#[path = "support/liquid_scroll_scene.rs"]
mod liquid_scroll_scene;

use liquid_scroll_scene::{
    GlassUnderlay, KEYBOARD_BUDGET_BYTES, LiquidBackdrop, ReceiptHomeConfig, RowControl,
    ScrollScene, SnippetsFrame, create_rgba_target, run_scroll_scene,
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

fn run_liquid_cards_sample(
    backdrop: LiquidBackdrop,
    control: RowControl,
) -> Option<liquid_scroll_scene::ScrollSample> {
    let Ok((_lock, renderer)) =
        support::headless_renderer_parts_with_display_format(wgpu::TextureFormat::Rgba8Unorm)
    else {
        return None;
    };
    Some(run_scroll_scene(
        renderer,
        ScrollScene::LiquidCards(backdrop, control),
        6,
        11,
        |_, _, _| {},
    ))
}

#[test]
fn scrolled_liquid_cards_share_one_stage_and_reuse_unclipped_backdrops() {
    let Some(sample) = run_liquid_cards_sample(LiquidBackdrop::Solid, RowControl::Plain) else {
        return;
    };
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

// The last frame of cards that scroll with a band of color under each, and how
// many of its panes the renderer took from the frames before it.
fn scrolled_with_bands(budget: GpuMemoryBudget) -> Option<(Vec<u8>, u32)> {
    let Ok((_lock, mut renderer)) =
        support::headless_renderer_parts_with_display_format(wgpu::TextureFormat::Rgba8Unorm)
    else {
        return None;
    };
    renderer.set_memory_budget(budget);
    let mut pixels = Vec::new();
    let sample = run_scroll_scene(
        renderer,
        ScrollScene::LiquidCards(LiquidBackdrop::Bands, RowControl::Plain),
        6,
        11,
        |device, queue, texture| pixels = support::read_texture(device, queue, texture),
    );
    Some((pixels, sample.stats.layer_cache_hits_by_kind[1]))
}

#[test]
fn a_card_that_scrolls_with_its_backdrop_keeps_a_pane_like_a_fresh_one() {
    let Some((kept, hits)) = scrolled_with_bands(GpuMemoryBudget::default()) else {
        return;
    };
    let (fresh, misses) =
        scrolled_with_bands(GpuMemoryBudget::new(0)).expect("the renderer started once before");
    assert_eq!(misses, 0, "a renderer without memory keeps no pane");
    assert!(hits > 0, "the cards draw their panes anew in each frame");
    // The shader rounds in another way at another place of the page.
    let most = kept.iter().zip(&fresh).map(|(a, b)| a.abs_diff(*b)).max();
    assert!(
        most <= Some(1),
        "a kept pane differs from a fresh one by {most:?}"
    );
}

#[test]
fn scrolled_liquid_cards_with_edge_effect_batch_into_two_stages() {
    let Some(sample) = run_liquid_cards_sample(LiquidBackdrop::AuroraWithEdge, RowControl::Plain)
    else {
        return;
    };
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
fn scrolled_liquid_cards_with_resting_toggles_stay_unisolated_and_batched() {
    let Some(sample) =
        run_liquid_cards_sample(LiquidBackdrop::AuroraWithEdge, RowControl::WithToggle)
    else {
        return;
    };
    let stats = &sample.stats;
    assert_eq!(
        stats.isolated_layer_renders, 0,
        "resting LiquidToggle thumbs must not isolate enclosing LiquidCard layers: {stats:?}"
    );
    assert_eq!(
        stats.stages, 2,
        "cards containing resting LiquidToggle controls must keep two backdrop stages: {stats:?}"
    );
    assert_eq!(
        stats.offscreen_news, 0,
        "steady scroll with resting LiquidToggle controls must allocate no transient targets: {stats:?}"
    );
    assert!(
        stats.pass_count <= 5,
        "aurora LiquidCard scroll with resting toggles must stay at or below five passes: {stats:?}"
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
            frame: SnippetsFrame::Full,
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

fn assert_opaque_cover_skips_glass(frame: SnippetsFrame) {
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
            frame,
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
        "an opaque cover must skip occluded backdrop stages: {:?}",
        covered.stats
    );
    assert_eq!(
        covered.stats.shadow_shape_cache_hits + covered.stats.shadow_shape_cache_misses,
        0,
        "an opaque cover must skip occluded shadows: {:?}",
        covered.stats
    );
    assert_eq!(
        covered.stats.shader_pixels, 0,
        "an opaque cover must skip occluded foreground shader children: {:?}",
        covered.stats
    );
    assert_eq!(
        covered.stats.layer_cache_hits, 0,
        "an opaque cover must not touch occluded child layer cache entries: {:?}",
        covered.stats
    );
    drop(_lock);
    let (_lock, bare_renderer) =
        support::headless_renderer_parts_with_display_format(wgpu::TextureFormat::Rgba8Unorm)
            .expect("second headless renderer");
    let mut bare_pixels = Vec::new();
    let bare = run_scroll_scene(
        bare_renderer,
        ScrollScene::Snippets {
            underlay: GlassUnderlay::None,
            frame,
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
        covered.stats.shape_interior_draws, bare.stats.shape_interior_draws,
        "skipping occluded shader children must preserve interiors-first draws: covered={:?} bare={:?}",
        covered.stats, bare.stats
    );
    if matches!(frame, SnippetsFrame::Partial) {
        assert_eq!(
            covered.stats.repainted_pixels, bare.stats.repainted_pixels,
            "occluded backdrops must not widen window damage: covered={:?} bare={:?}",
            covered.stats, bare.stats
        );
    }
    assert_eq!(
        covered_pixels, bare_pixels,
        "skipping occluded content beneath an opaque cover must preserve output bytes"
    );
}

#[test]
fn opaque_full_cover_skips_occluded_backdrops_and_shadows() {
    assert_opaque_cover_skips_glass(SnippetsFrame::Full);
}

#[test]
fn opaque_partial_cover_skips_occluded_backdrops_and_shadows() {
    assert_opaque_cover_skips_glass(SnippetsFrame::Partial);
}

fn render_160_scene(label: &str, content: impl Fn() + 'static) -> (Vec<u8>, u32) {
    let (_lock, renderer) =
        support::headless_renderer_parts_with_display_format(wgpu::TextureFormat::Rgba8Unorm)
            .expect("headless renderer");
    let device = renderer.try_device().expect("renderer device").clone();
    let queue = renderer
        .try_queue_for_tests()
        .expect("renderer queue")
        .clone();
    let (width, height) = (160_u32, 160_u32);
    let (texture, view) = create_rgba_target(&device, label, width, height);
    let mut shell = AppShell::new_with_size_and_density(
        renderer,
        location_key(file!(), line!(), column!()),
        content,
        (width, height),
        (width as f32, height as f32),
        1.0,
    );
    shell.update();
    let outcome = shell
        .renderer()
        .render_swapchain_image_for_tests(&texture, &view, 0, 1, false)
        .expect("render succeeds");
    assert_eq!(
        outcome,
        cranpose_render_wgpu::PresentOutcome::Presented,
        "test scene frame must present"
    );
    let stages = shell.renderer().last_frame_stats().expect("stats").stages;
    (support::read_texture(&device, &queue, &texture), stages)
}

fn tinted_clear_glass(tint: Color) -> RenderEffect {
    let colors = LiquidColors::light(Color::rgba(0.0, 0.48, 1.0, 1.0));
    Glass::clear().tint(tint).blur_radius(0.0).backdrop_effect(
        &colors,
        1.0,
        GlassDynamics::default(),
    )
}

fn render_partially_occluded_neighbor(lower_tint: Color) -> Vec<u8> {
    render_160_scene("occluded neighbor target", move || {
        let lower_effect = tinted_clear_glass(lower_tint);
        Box(
            Modifier::empty()
                .size_points(160.0, 160.0)
                .background(Color::rgba(0.1, 0.1, 0.1, 1.0)),
            BoxSpec::default(),
            move || {
                let lower_effect = lower_effect.clone();
                Box(
                    Modifier::empty()
                        .offset(20.0, 20.0)
                        .size_points(40.0, 40.0)
                        .graphics_layer(move || GraphicsLayer {
                            backdrop_effect: Some(lower_effect.clone()),
                            clip: true,
                            ..Default::default()
                        }),
                    BoxSpec::default(),
                    || {},
                );
                Box(
                    Modifier::empty()
                        .offset(62.0, 20.0)
                        .size_points(40.0, 40.0)
                        .graphics_layer(|| GraphicsLayer {
                            backdrop_effect: Some(RenderEffect::blur(16.0)),
                            clip: true,
                            ..Default::default()
                        }),
                    BoxSpec::default(),
                    || {},
                );
                Box(
                    Modifier::empty()
                        .offset(20.0, 20.0)
                        .size_points(40.0, 40.0)
                        .background(Color::rgba(0.0, 0.0, 0.0, 1.0)),
                    BoxSpec::default(),
                    || {},
                );
            },
        );
    })
    .0
}

#[test]
fn opaque_partial_cover_keeps_backdrop_sampled_by_intermediate_blur() {
    let Ok((lock, _)) =
        support::headless_renderer_parts_with_display_format(wgpu::TextureFormat::Rgba8Unorm)
    else {
        return;
    };
    drop(lock);
    let red = render_partially_occluded_neighbor(Color::rgba(1.0, 0.0, 0.0, 0.9));
    let green = render_partially_occluded_neighbor(Color::rgba(0.0, 1.0, 0.0, 0.9));
    assert_ne!(
        red, green,
        "an unoccluded blur below the opaque cover must still observe the covered glass"
    );
}

fn render_cover_blend_scene(
    underlay_tint: Option<Color>,
    cover_width: f32,
    translucent_overlay: Option<Color>,
) -> (Vec<u8>, u32) {
    render_160_scene("cover blend target", move || {
        let glass = underlay_tint.map(tinted_clear_glass);
        Box(
            Modifier::empty()
                .size_points(160.0, 160.0)
                .background(Color::rgba(0.12, 0.16, 0.24, 1.0)),
            BoxSpec::default(),
            move || {
                if let Some(effect) = glass.clone() {
                    Box(
                        Modifier::empty()
                            .offset(20.0, 20.0)
                            .size_points(60.0, 60.0)
                            .graphics_layer(move || GraphicsLayer {
                                backdrop_effect: Some(effect.clone()),
                                clip: true,
                                ..Default::default()
                            }),
                        BoxSpec::default(),
                        || {},
                    );
                }
                Box(
                    Modifier::empty()
                        .offset(20.0, 20.0)
                        .size_points(cover_width, 60.0)
                        .background(Color::rgba(0.10, 0.20, 0.30, 1.0)),
                    BoxSpec::default(),
                    || {},
                );
                if let Some(overlay) = translucent_overlay {
                    Box(
                        Modifier::empty()
                            .offset(10.0, 10.0)
                            .size_points(80.0, 80.0)
                            .background(overlay),
                        BoxSpec::default(),
                        || {},
                    );
                }
            },
        );
    })
}

#[test]
fn opaque_partial_cover_preserves_translucent_overlay_blend_order() {
    let Ok((lock, _)) =
        support::headless_renderer_parts_with_display_format(wgpu::TextureFormat::Rgba8Unorm)
    else {
        return;
    };
    drop(lock);
    let overlay = Some(Color::rgba(0.90, 0.25, 0.15, 0.45));
    let (with_glass, stages) =
        render_cover_blend_scene(Some(Color::rgba(0.10, 0.95, 0.20, 0.90)), 60.0, overlay);
    let (without_glass, _) = render_cover_blend_scene(None, 60.0, overlay);
    assert_eq!(
        stages, 0,
        "fully covered glass beneath opaque rect must cull"
    );
    assert_eq!(
        with_glass, without_glass,
        "translucent overlay above an opaque cover must blend identically without covered glass"
    );
}

#[test]
fn opaque_rect_partly_covering_glass_keeps_exposed_region_and_blend_order() {
    let Ok((lock, _)) =
        support::headless_renderer_parts_with_display_format(wgpu::TextureFormat::Rgba8Unorm)
    else {
        return;
    };
    drop(lock);
    let (red, red_stages) =
        render_cover_blend_scene(Some(Color::rgba(1.0, 0.0, 0.0, 0.90)), 30.0, None);
    let (green, green_stages) =
        render_cover_blend_scene(Some(Color::rgba(0.0, 1.0, 0.0, 0.90)), 30.0, None);
    assert!(
        red_stages > 0 && green_stages > 0,
        "partly covered glass must stay active"
    );
    let pixel = |buf: &[u8], x: usize, y: usize| -> [u8; 4] {
        let offset = (y * 160 + x) * 4;
        [
            buf[offset],
            buf[offset + 1],
            buf[offset + 2],
            buf[offset + 3],
        ]
    };
    assert_eq!(
        pixel(&red, 35, 50),
        pixel(&green, 35, 50),
        "opaque rect must still overwrite the covered left half"
    );
    assert_ne!(
        pixel(&red, 65, 50),
        pixel(&green, 65, 50),
        "exposed right half of partly covered glass must remain visible"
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

#[test]
fn resting_glass_keys_bake_foreground_shader_and_keep_single_damage_rect() {
    let Ok((_lock, renderer)) =
        support::headless_renderer_parts_with_display_format(wgpu::TextureFormat::Rgba8Unorm)
    else {
        return;
    };
    let mut partial_pixels = Vec::new();
    let sample = run_scroll_scene(
        renderer,
        ScrollScene::Snippets {
            underlay: GlassUnderlay::ThirtyKeys,
            frame: SnippetsFrame::Partial,
            alpha_u8: 250,
            budget_bytes: None,
        },
        10,
        11,
        |device, queue, texture| {
            partial_pixels = support::read_texture(device, queue, texture);
        },
    );
    let stats = &sample.stats;
    assert_eq!(
        stats.shader_pixels, 0,
        "resting glass key foreground masks must bake into cached blits: {stats:?}"
    );
    assert_eq!(
        stats.layer_cache_hits_by_kind[0], 0,
        "baking foreground masks must retire unmasked source entries: {stats:?}"
    );
    assert_eq!(
        stats.layer_cache_hits_by_kind[4], 30,
        "all 30 resting glass keys must hit cached foreground effect entries: {stats:?}"
    );
    assert!(
        stats.shape_interior_draws >= 1,
        "baking foreground shaders must keep interiors-first enabled: {stats:?}"
    );
    assert!(
        stats.draw_calls <= 110,
        "clustered backdrop damage must not shatter draws into slivers: {stats:?}"
    );
    assert!(
        stats.shape_fill_pixels <= 10_000_000,
        "single merged damage rect must not multiply shape fills: {stats:?}"
    );
    drop(_lock);

    // Compare against a run with window damage ablated so full-frame draw
    // pixels match the partial-damage frame byte-for-byte.
    let (_lock, full_renderer) =
        support::headless_renderer_parts_with_display_format(wgpu::TextureFormat::Rgba8Unorm)
            .expect("second headless renderer");
    cranpose_core::debug_toggles::set_debug_toggle("CRANPOSE_ABLATE", Some("window_damage"));
    let mut full_pixels = Vec::new();
    let _full = run_scroll_scene(
        full_renderer,
        ScrollScene::Snippets {
            underlay: GlassUnderlay::ThirtyKeys,
            frame: SnippetsFrame::Partial,
            alpha_u8: 250,
            budget_bytes: None,
        },
        10,
        11,
        |device, queue, texture| {
            full_pixels = support::read_texture(device, queue, texture);
        },
    );
    cranpose_core::debug_toggles::set_debug_toggle("CRANPOSE_ABLATE", None);
    assert_eq!(
        partial_pixels, full_pixels,
        "clustered partial damage with baked foreground shaders must match full draw bytes"
    );
}

#[test]
fn resting_liquid_card_behind_glass_retires_source_without_backdrop_miss() {
    let Ok((_lock, renderer)) =
        support::headless_renderer_parts_with_display_format(wgpu::TextureFormat::Rgba8Unorm)
    else {
        return;
    };
    let (width, height) = (240_u32, 240_u32);
    let mut shell = AppShell::new_with_size_and_density(
        renderer,
        location_key(file!(), line!(), column!()),
        || {
            LiquidTheme(LiquidThemeSpec::system(SchemeMode::Dark), || {
                Box(
                    Modifier::empty()
                        .size_points(240.0, 240.0)
                        .background(Color::rgba(0.08, 0.10, 0.16, 1.0)),
                    BoxSpec::default(),
                    || {
                        Box(
                            Modifier::empty()
                                .offset(20.0, 20.0)
                                .size_points(140.0, 120.0),
                            BoxSpec::default(),
                            || {
                                LiquidCard(Modifier::empty().fill_max_size(), || {
                                    Text("Card", Modifier::empty(), TextStyle::default());
                                });
                            },
                        );
                        GlassSurface(
                            Modifier::empty()
                                .offset(80.0, 60.0)
                                .size_points(120.0, 120.0),
                            Glass::regular(),
                            || {},
                        );
                    },
                );
            });
        },
        (width, height),
        (240.0, 240.0),
        1.0,
    );
    shell.update();
    let before_bake = support::settle(|| support::update_and_capture(&mut shell, width, height));

    // Advance past RESTING_SHADER_PATIENCE so the LiquidCard foreground shader
    // bakes and promotes from Shader to Blit under the overlapping GlassSurface.
    let mut promote_backdrop_misses = 0_u32;
    let mut after_bake = before_bake.clone();
    let mut final_stats = None;
    for _ in 0..10 {
        let (stats, frame) = support::update_and_capture(&mut shell, width, height);
        if stats.layer_cache_hits_by_kind[4] > 0 {
            promote_backdrop_misses += stats.layer_cache_misses_by_kind[1];
        }
        after_bake = frame;
        final_stats = Some(stats);
    }
    let stats = final_stats.expect("final stats");
    assert_eq!(
        stats.shader_pixels, 0,
        "resting LiquidCard behind glass must bake its foreground shader: {stats:?}"
    );
    assert_eq!(
        stats.layer_cache_hits_by_kind[0], 0,
        "source surface must be retired once foreground effect is cached: {stats:?}"
    );
    assert!(
        stats.layer_cache_hits_by_kind[4] >= 1,
        "resting LiquidCard foreground must hit cached effect entry: {stats:?}"
    );
    assert_eq!(
        promote_backdrop_misses, 0,
        "promoting foreground shader to cached blit must not invalidate overlapping glass backdrops"
    );
    let max_delta = support::max_channel_delta(&after_bake.pixels, &before_bake.pixels);
    assert!(
        max_delta <= 1,
        "baked foreground shader pixels must match pre-bake shader tail within 1 LSB: max_delta={max_delta}"
    );
}

#[test]
fn receipt_home_scroll_batches_overlays_and_shadowed_cards() {
    let Ok((_lock, renderer)) =
        support::headless_renderer_parts_with_display_format(wgpu::TextureFormat::Rgba8Unorm)
    else {
        return;
    };
    let mut pixels = Vec::new();
    let sample = run_scroll_scene(
        renderer,
        ScrollScene::ReceiptHome(ReceiptHomeConfig {
            drop_shadow: true,
            nested_thumb_clip: false,
            read_first_visible: false,
            top_blur: true,
            tab_bar: true,
        }),
        6,
        11,
        |device, queue, texture| {
            pixels = support::read_texture(device, queue, texture);
        },
    );
    assert!(
        sample.median_ms.is_finite() && sample.cpu_median_ms.is_finite(),
        "receipt home scroll sample must record finite GPU and CPU times"
    );
    assert!(
        !pixels.is_empty(),
        "receipt home scroll must render pixels to the swapchain"
    );
    let stats = &sample.stats;
    assert!(
        stats.stages <= 3,
        "resting LiquidTabBar over top gradient blur must resolve in at most three backdrop stages: {stats:?}"
    );
    assert!(
        stats.blur_passes <= 2,
        "top gradient blur and tab bar in the same stage must share one blur pass: {stats:?}"
    );
    assert!(
        stats.pass_count <= 7,
        "receipt home scroll must skip redundant mid-frame full-page flushes: {stats:?}"
    );
    assert!(
        stats.pass_pixels <= 19_500_000,
        "receipt home scroll pass megapixels must stay near 18.7 MP: {stats:?}"
    );
    assert!(
        stats.copy_count <= 1,
        "receipt home scroll must use at most one backdrop copy: {stats:?}"
    );
    assert_eq!(
        stats.offscreen_news, 0,
        "steady receipt home scroll must allocate no new transient offscreen targets: {stats:?}"
    );
    assert!(
        stats.draw_calls <= 54,
        "shadowed receipt cards must coalesce shape and text draws across cached drop shadows: {stats:?}"
    );
}
