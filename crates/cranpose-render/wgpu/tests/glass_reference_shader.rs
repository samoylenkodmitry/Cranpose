use cranpose_liquid::{Glass, GlassDynamics, GlassMorph, LiquidColors, LiquidShape};
use cranpose_render_common::graph::{LayerNode, ProjectiveTransform, RenderNode};
use cranpose_render_wgpu::CapturedFrame;
use cranpose_ui_graphics::{
    Brush, Color, GLASS_ACTIVITY_UNIFORM, GLASS_ADAPTIVE_FROST_UNIFORM,
    GLASS_LIGHT_DIRECTION_UNIFORM, GraphicsLayer, LIQUID_GLASS_WGSL, Point,
    RUNTIME_SHADER_PRELUDE_WGSL, Rect, RenderEffect, RuntimeShader, SubstrateSpec, TileMode,
    specialize_liquid_glass,
};
use support::{brush_rect, solid_rect};

use crate::{shared_test_support, support};

/// The frozen glass fragment stage after the runtime shader prelude.
fn reference_wgsl() -> &'static str {
    static SOURCE: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
        format!(
            "{RUNTIME_SHADER_PRELUDE_WGSL}{}",
            include_str!("fixtures/liquid_glass_reference.wgsl")
        )
    });
    &SOURCE
}
pub(crate) const FRAME_WIDTH: u32 = 360;
const FRAME_HEIGHT: u32 = 240;

fn rect(x: f32, y: f32, width: f32, height: f32) -> Rect {
    Rect {
        x,
        y,
        width,
        height,
    }
}

fn resourced_shader(shader: &RuntimeShader, source: &str) -> RuntimeShader {
    let mut copy = RuntimeShader::new(source);
    for (index, value) in shader.uniforms().iter().enumerate() {
        copy.set_float(index, *value);
    }
    for (name, value) in shader.overrides() {
        if source.contains(&format!("override {name}:")) {
            copy.set_override(name, *value);
        }
    }
    copy.set_input_padding(shader.input_padding());
    copy.set_output_padding(shader.output_padding());
    copy.set_output_support(shader.output_support());
    copy.set_sample_domain(shader.sample_domain());
    copy.set_substrates(shader.substrates());
    copy.set_batched_source(shader.batched_source());
    copy
}

fn resourced(effect: &RenderEffect, source: &str) -> RenderEffect {
    match effect {
        RenderEffect::Shader { shader } => {
            RenderEffect::runtime_shader(resourced_shader(shader, source))
        }
        RenderEffect::Chain { first, second } => {
            resourced(first, source).then(resourced(second, source))
        }
        other => other.clone(),
    }
}

fn card_glass(shape: LiquidShape) -> Glass {
    card_glass_with_dispersion(shape, 1.0)
}

fn card_glass_with_dispersion(shape: LiquidShape, dispersion: f32) -> Glass {
    Glass::frosted()
        .shape(shape)
        .no_clip()
        .blur_radius(0.0)
        .refraction_depth(0.58)
        .refraction_curve(0.62)
        .dispersion(dispersion)
        .transmission_refraction(0.72)
        .highlight(0.72)
        .adaptive_frost(Color::from_rgb_u8(230, 230, 250), 0.42)
}

fn lens_glass(blur: f32) -> Glass {
    Glass::frosted()
        .shape(LiquidShape::RoundedRect(12.0))
        .blur_radius(blur)
        .shadow(false)
        .no_clip()
}

fn glass_layer(
    node: Rect,
    effect: RenderEffect,
    alpha: f32,
    children: Vec<RenderNode>,
    source: &str,
) -> RenderNode {
    RenderNode::Layer(Box::new(shared_test_support::layer_node(
        rect(0.0, 0.0, node.width, node.height),
        ProjectiveTransform::translation(node.x, node.y),
        GraphicsLayer {
            backdrop_effect: Some(resourced(&effect, source)),
            alpha,
            ..GraphicsLayer::default()
        },
        children,
    )))
}

fn backdrop() -> Vec<RenderNode> {
    let mut children = vec![brush_rect(
        rect(0.0, 0.0, FRAME_WIDTH as f32, FRAME_HEIGHT as f32),
        Brush::radial_gradient_stops(
            vec![
                (0.0, Color::from_rgb_u8(90, 70, 140)),
                (0.6, Color::from_rgb_u8(30, 26, 60)),
                (1.0, Color::from_rgb_u8(8, 8, 20)),
            ],
            Point::new(FRAME_WIDTH as f32 * 0.4, FRAME_HEIGHT as f32 * 0.3),
            FRAME_WIDTH as f32 * 0.9,
            TileMode::Clamp,
        ),
    )];
    for i in 0..80u32 {
        let x = (i as f32 * 41.3) % FRAME_WIDTH as f32;
        let y = (i as f32 * 23.7) % FRAME_HEIGHT as f32;
        let size = 1.0 + (i % 4) as f32;
        children.push(solid_rect(
            rect(x, y, size, size),
            Color::from_rgba_u8(255, 240, 200, 150 + (i % 4) as u8 * 25),
        ));
    }
    children
}

fn cards(source: &str, alpha: f32, with_content: bool) -> LayerNode {
    let colors = LiquidColors::dark(Color::from_rgb_u8(120, 140, 255));
    let mut children = backdrop();
    for (node, shape, density) in [
        (
            rect(24.0, 20.0, 200.0, 90.0),
            LiquidShape::RoundedRect(18.0),
            1.0,
        ),
        (rect(240.0, 20.0, 100.0, 100.0), LiquidShape::Capsule, 2.0),
        (
            rect(24.0, 130.0, 300.0, 90.0),
            LiquidShape::RoundedRect(4.0),
            1.5,
        ),
    ] {
        let effect = card_glass(shape).backdrop_effect(&colors, density, GlassDynamics::default());
        let content = if with_content {
            vec![solid_rect(
                rect(12.0, 12.0, node.width * 0.5, 16.0),
                Color::from_rgba_u8(255, 255, 255, 200),
            )]
        } else {
            Vec::new()
        };
        children.push(glass_layer(node, effect, alpha, content, source));
    }
    support::page_graph(FRAME_WIDTH, FRAME_HEIGHT, children)
}

fn lenses(source: &str) -> LayerNode {
    let colors = LiquidColors::dark(Color::from_rgb_u8(120, 140, 255));
    let mut children = backdrop();
    let small = rect(20.0, 20.0, 160.0, 90.0);
    children.push(glass_layer(
        small,
        lens_glass(12.0).backdrop_effect(
            &colors,
            1.0,
            support::morphing_lens_dynamics(small, (80.0, 45.0, 120.0, 40.0, -1.0)),
        ),
        1.0,
        Vec::new(),
        source,
    ));
    let large = rect(30.0, 30.0, 300.0, 200.0);
    children.push(glass_layer(
        large,
        lens_glass(24.0).backdrop_effect(
            &colors,
            2.0,
            support::morphing_lens_dynamics(large, (150.0, 100.0, 220.0, 120.0, 30.0)),
        ),
        0.9,
        Vec::new(),
        source,
    ));
    support::page_graph(FRAME_WIDTH, FRAME_HEIGHT, children)
}

pub(crate) fn variants(source: &str) -> LayerNode {
    variants_with_dispersion(source, 1.0)
}

fn variants_with_dispersion(source: &str, dispersion: f32) -> LayerNode {
    let colors = LiquidColors::dark(Color::from_rgb_u8(120, 140, 255));
    let mut children = backdrop();
    let lens = rect(24.0, 20.0, 200.0, 90.0);
    children.push(glass_layer(
        lens,
        Glass::lens()
            .shape(LiquidShape::RoundedRect(18.0))
            .no_clip()
            .blur_radius(0.0)
            .dispersion(dispersion)
            .highlight(0.72)
            .backdrop_effect(&colors, 1.5, GlassDynamics::default()),
        1.0,
        Vec::new(),
        source,
    ));
    let resting = rect(24.0, 130.0, 300.0, 90.0);
    children.push(glass_layer(
        resting,
        card_glass_with_dispersion(LiquidShape::RoundedRect(4.0), dispersion).backdrop_effect(
            &colors,
            1.5,
            GlassDynamics {
                activity: Some(0.5),
                resting_tint: Some(Color::from_rgba_u8(40, 40, 80, 120)),
                ..GlassDynamics::default()
            },
        ),
        1.0,
        Vec::new(),
        source,
    ));
    support::page_graph(FRAME_WIDTH, FRAME_HEIGHT, children)
}

// `source` without the adaptive frost block, found by its braces: the
// embedded shader text keeps no indentation.
fn without_adaptive_block(source: &str) -> String {
    let start = source
        .find("if adaptive_frost > 0.0{\n")
        .expect("the adaptive frost block");
    let mut depth = 0usize;
    let end = source[start..]
        .char_indices()
        .find_map(|(at, character)| {
            match character {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(start + at + '}'.len_utf8());
                    }
                }
                _ => {}
            }
            None
        })
        .expect("the adaptive frost block's end");
    format!("{}{}", &source[..start], &source[end..])
}

fn with_substrates(effect: RenderEffect, substrates: Vec<SubstrateSpec>) -> RenderEffect {
    match effect {
        RenderEffect::Shader { mut shader } => {
            std::sync::Arc::make_mut(&mut shader).set_substrates(&substrates);
            RenderEffect::Shader { shader }
        }
        other => other,
    }
}

fn frosted_at(effect: RenderEffect, frost: f32, activity: f32) -> RenderEffect {
    match effect {
        RenderEffect::Shader { mut shader } => {
            std::sync::Arc::make_mut(&mut shader).set_float(GLASS_ADAPTIVE_FROST_UNIFORM, frost);
            std::sync::Arc::make_mut(&mut shader).set_float(GLASS_ACTIVITY_UNIFORM, activity);
            specialize_liquid_glass(std::sync::Arc::make_mut(&mut shader));
            RenderEffect::Shader { shader }
        }
        other => other,
    }
}

fn declared_substrates(effect: &RenderEffect) -> Vec<SubstrateSpec> {
    match effect {
        RenderEffect::Shader { shader } => shader.substrates().to_vec(),
        _ => Vec::new(),
    }
}

fn frosted_card(
    frost: f32,
    activity: f32,
    source: &str,
    substrates: Option<Vec<SubstrateSpec>>,
) -> LayerNode {
    frosted_card_with_depth(frost, activity, source, substrates, 0.58)
}

fn frosted_card_with_depth(
    frost: f32,
    activity: f32,
    source: &str,
    substrates: Option<Vec<SubstrateSpec>>,
    depth: f32,
) -> LayerNode {
    let colors = LiquidColors::dark(Color::from_rgb_u8(120, 140, 255));
    let mut children = backdrop();
    let node = rect(24.0, 20.0, 300.0, 200.0);
    let effect = card_glass(LiquidShape::RoundedRect(18.0))
        .refraction_depth(depth)
        .adaptive_frost(Color::from_rgb_u8(40, 34, 70), 0.42)
        .backdrop_effect(
            &colors,
            1.5,
            GlassDynamics {
                activity: Some(activity),
                resting_tint: Some(Color::from_rgba_u8(40, 40, 80, 120)),
                ..GlassDynamics::default()
            },
        );
    let effect = frosted_at(effect, frost, activity);
    let expected = vec![SubstrateSpec::Blur { radius_px: 24.0 }];
    assert_eq!(
        declared_substrates(&effect),
        if frost > 0.0 { expected } else { Vec::new() },
        "the control must declare exactly the substrate its frost and density imply"
    );
    let effect = match substrates {
        Some(substrates) => with_substrates(effect, substrates),
        None => effect,
    };
    children.push(glass_layer(node, effect, 1.0, Vec::new(), source));
    support::page_graph(FRAME_WIDTH, FRAME_HEIGHT, children)
}

pub(crate) fn capture(
    renderer: &mut support::LockedRenderer,
    graph: &LayerNode,
    root_scale: f32,
) -> CapturedFrame {
    support::capture_settled(renderer, |renderer| {
        support::capture_graph_with_scale(renderer, graph, FRAME_WIDTH, FRAME_HEIGHT, root_scale)
    })
}

fn assert_matches_reference(
    renderer: &mut support::LockedRenderer,
    label: &str,
    graph: impl Fn(&str) -> LayerNode,
    root_scale: f32,
) {
    let frozen = capture(renderer, &graph(reference_wgsl()), root_scale);
    let current = capture(renderer, &graph(LIQUID_GLASS_WGSL), root_scale);
    // A step of rounding is not a picture change: drivers compile the two
    // shaders' equal arithmetic in different orders, and one channel of one
    // pixel came out a step apart on Intel and NVIDIA (#859). A lens lands in
    // an 8-bit stage target and then on the 8-bit page, so each rounding can
    // split the two by a step.
    let differing =
        support::pixels_differing_beyond(FRAME_WIDTH, &frozen.pixels, &current.pixels, 2);
    assert!(
        differing.is_empty(),
        "{label}: the shipped glass shader renders differently from tests/fixtures/liquid_glass_reference.wgsl; a deliberate picture change re-freezes that file in the same commit: {}",
        support::describe_differing(&differing)
    );
    assert!(
        support::distinct_colors(&frozen.pixels) > 64,
        "{label}: the reference render is too flat to prove anything"
    );
}

#[test]
fn cards_on_the_page_path_match_the_reference_shader() {
    let Ok(mut renderer) = support::headless_renderer() else {
        eprintln!("skipping (headless WGPU init failed)");
        return;
    };
    assert_matches_reference(&mut renderer, "page cards", |s| cards(s, 1.0, false), 1.0);
}

#[test]
fn cards_on_the_child_path_with_content_match_the_reference_shader() {
    let Ok(mut renderer) = support::headless_renderer() else {
        eprintln!("skipping (headless WGPU init failed)");
        return;
    };
    assert_matches_reference(&mut renderer, "child cards", |s| cards(s, 0.9, true), 1.0);
    assert_matches_reference(
        &mut renderer,
        "page cards with content",
        |s| cards(s, 1.0, true),
        1.0,
    );
}

#[test]
fn cards_at_a_fractional_scale_match_the_reference_shader() {
    let Ok(mut renderer) = support::headless_renderer() else {
        eprintln!("skipping (headless WGPU init failed)");
        return;
    };
    assert_matches_reference(
        &mut renderer,
        "cards at 1.5x",
        |s| cards(s, 1.0, false),
        1.5,
    );
    assert_matches_reference(
        &mut renderer,
        "child cards at 0.75x",
        |s| cards(s, 0.9, true),
        0.75,
    );
}

#[test]
fn glass_interior_coverage_matches_the_reference_through_material_activity() {
    let mut renderer = support::headless_renderer().expect("headless WGPU init failed");
    for activity in [0.0, 0.1, 0.5, 0.999_999, 1.0] {
        for depth in [0.0, 0.04, 0.58, 2.0] {
            assert_matches_reference(
                &mut renderer,
                &format!("activity {activity} with depth {depth}"),
                |source| frosted_card_with_depth(0.42, activity, source, None, depth),
                1.5,
            );
        }
    }
}

#[test]
fn changing_light_direction_preserves_reference_pixels() {
    let mut renderer = support::headless_renderer().expect("headless WGPU init failed");
    let colors = LiquidColors::dark(Color::from_rgb_u8(120, 140, 255));
    let RenderEffect::Shader { shader } = card_glass(LiquidShape::RoundedRect(18.0))
        .backdrop_effect(&colors, 1.5, GlassDynamics::default())
    else {
        panic!("the card must use one runtime shader");
    };
    let mut shader = (*shader).clone();
    let mut previous = None;
    for (x, y) in [(0.0, 1.0), (1.0, 0.0), (0.0, -1.0), (0.6, 0.8), (0.0, 0.0)] {
        shader.set_float(GLASS_LIGHT_DIRECTION_UNIFORM, x);
        shader.set_float(GLASS_LIGHT_DIRECTION_UNIFORM + 1, y);
        specialize_liquid_glass(&mut shader);
        let graph = |source: &str| {
            let mut children = backdrop();
            children.push(glass_layer(
                rect(24.0, 20.0, 300.0, 200.0),
                RenderEffect::runtime_shader(shader.clone()),
                1.0,
                Vec::new(),
                source,
            ));
            support::page_graph(FRAME_WIDTH, FRAME_HEIGHT, children)
        };
        assert_matches_reference(
            &mut renderer,
            &format!("light direction ({x}, {y})"),
            graph,
            1.5,
        );
        let frame = capture(&mut renderer, &graph(LIQUID_GLASS_WGSL), 1.5);
        if let Some(previous) = previous {
            assert!(
                frame.pixels != previous,
                "changing light must move the rim glow"
            );
        }
        previous = Some(frame.pixels);
    }
}

#[test]
fn surface_and_lens_rims_match_reference_at_physical_refraction_depths() {
    let mut renderer = support::headless_renderer().expect("headless WGPU init failed");
    let colors = LiquidColors::dark(Color::from_rgb_u8(120, 140, 255));
    for glass in [Glass::frosted(), Glass::lens()] {
        for depth in [0.0, 40.0, 240.0] {
            for activity in [0.2, 1.0] {
                assert_matches_reference(
                    &mut renderer,
                    &format!(
                        "{:?} rim at depth {depth}, activity {activity}",
                        glass.variant
                    ),
                    |source| {
                        let mut children = backdrop();
                        let effect = glass
                            .clone()
                            .shape(LiquidShape::RoundedRect(18.0))
                            .no_clip()
                            .refraction_depth_dp(depth)
                            .blur_radius(0.0)
                            .shadow(false)
                            .backdrop_effect(
                                &colors,
                                1.5,
                                GlassDynamics {
                                    activity: Some(activity),
                                    ..GlassDynamics::default()
                                },
                            );
                        children.push(glass_layer(
                            rect(24.0, 20.0, 300.0, 200.0),
                            effect,
                            1.0,
                            Vec::new(),
                            source,
                        ));
                        support::page_graph(FRAME_WIDTH, FRAME_HEIGHT, children)
                    },
                    1.5,
                );
            }
        }
    }
}

#[test]
fn inset_glass_keeps_its_optical_halo_and_contact_shadow() {
    let mut renderer = support::headless_renderer().expect("headless WGPU init failed");
    let colors = LiquidColors::dark(Color::from_rgb_u8(120, 140, 255));
    for shadow in [false, true] {
        assert_matches_reference(
            &mut renderer,
            &format!("inset lens with shadow {shadow}"),
            |source| {
                let mut children = backdrop();
                let node = rect(24.0, 20.0, 300.0, 200.0);
                let effect = Glass::lens()
                    .shape(LiquidShape::RoundedRect(30.0))
                    .blur_radius(0.0)
                    .shadow(shadow)
                    .no_clip()
                    .backdrop_effect(
                        &colors,
                        1.5,
                        GlassDynamics {
                            morph: Some(GlassMorph {
                                node_size: (node.width, node.height),
                                primary: (150.0, 100.0, 220.0, 120.0, 30.0),
                                ..GlassMorph::default()
                            }),
                            ..GlassDynamics::default()
                        },
                    );
                children.push(glass_layer(node, effect, 1.0, Vec::new(), source));
                support::page_graph(FRAME_WIDTH, FRAME_HEIGHT, children)
            },
            1.5,
        );
    }
}

#[test]
fn lenses_with_blur_and_substrates_match_the_reference_shader() {
    let Ok(mut renderer) = support::headless_renderer() else {
        eprintln!("skipping (headless WGPU init failed)");
        return;
    };
    assert_matches_reference(&mut renderer, "lenses", lenses, 1.0);
    assert_matches_reference(&mut renderer, "lenses at 1.5x", lenses, 1.5);
}

#[test]
fn a_lens_variant_and_a_resting_card_match_the_reference_shader() {
    let Ok(mut renderer) = support::headless_renderer() else {
        eprintln!("skipping (headless WGPU init failed)");
        return;
    };
    for scale in [1.0, 1.5] {
        assert_matches_reference(
            &mut renderer,
            "lens variant and resting card",
            variants,
            scale,
        );
    }
}

fn assert_rest_agrees_and_activity_differs(
    renderer: &mut support::LockedRenderer,
    claim: &str,
    rest: &(LayerNode, LayerNode),
    active: &(LayerNode, LayerNode),
    tolerance: u8,
) {
    let differing_pixels =
        |a: &[u8], b: &[u8]| support::pixels_differing_beyond(FRAME_WIDTH, a, b, tolerance);
    let resting = capture(renderer, &rest.0, 1.0);
    let other = capture(renderer, &rest.1, 1.0);
    let differing = differing_pixels(&resting.pixels, &other.pixels);
    assert!(
        differing.is_empty(),
        "{claim}: {}",
        support::describe_differing(&differing)
    );
    assert!(
        support::distinct_colors(&resting.pixels) > 64,
        "the resting render is too flat to prove anything"
    );
    let active_a = capture(renderer, &active.0, 1.0);
    let active_b = capture(renderer, &active.1, 1.0);
    assert!(
        !differing_pixels(&active_a.pixels, &active_b.pixels).is_empty(),
        "an active glass runs the block and reads its substrate, so the same comparison must \
         see it"
    );
}

#[test]
fn a_resting_frosted_glass_never_runs_its_adaptive_block() {
    let Ok(mut renderer) = support::headless_renderer() else {
        eprintln!("skipping (headless WGPU init failed)");
        return;
    };
    let cut = without_adaptive_block(LIQUID_GLASS_WGSL);
    assert!(
        cut.len() < LIQUID_GLASS_WGSL.len()
            && LIQUID_GLASS_WGSL.contains("let adaptive_sample=sample_adaptive_neighborhood(")
            && !cut.contains("let adaptive_sample=sample_adaptive_neighborhood("),
        "the cut source must have lost the adaptive read and nothing else"
    );
    assert_rest_agrees_and_activity_differs(
        &mut renderer,
        "a resting glass returns before its adaptive block, so the shipped shader and the same \
         source without that block must agree at the same capture geometry",
        &(
            frosted_card(0.42, 0.0, LIQUID_GLASS_WGSL, None),
            frosted_card(0.42, 0.0, &cut, None),
        ),
        &(
            frosted_card(0.42, 0.5, LIQUID_GLASS_WGSL, None),
            frosted_card(0.42, 0.5, &cut, None),
        ),
        // The two programs compile apart, so a driver may round the same sums another way.
        1,
    );
}

#[test]
fn a_resting_frosted_glass_reads_no_substrate() {
    let Ok(mut renderer) = support::headless_renderer() else {
        eprintln!("skipping (headless WGPU init failed)");
        return;
    };
    let blur = vec![SubstrateSpec::Blur { radius_px: 24.0 }];
    assert_rest_agrees_and_activity_differs(
        &mut renderer,
        "a resting glass with a positive frost uniform declares its substrate and must render \
         byte for byte like one whose declaration is made explicit: the declaration sets the \
         capture geometry, and on Adreno a geometry change moves pixels even where the \
         substrate is never read",
        &(
            frosted_card(0.42, 0.0, LIQUID_GLASS_WGSL, None),
            frosted_card(0.42, 0.0, LIQUID_GLASS_WGSL, Some(blur)),
        ),
        &(
            frosted_card(0.42, 0.5, LIQUID_GLASS_WGSL, None),
            frosted_card(0.42, 0.5, LIQUID_GLASS_WGSL, Some(Vec::new())),
        ),
        0,
    );
}

#[test]
fn a_forced_dispersion_fold_renders_the_dispersive_card_as_its_dispersion_zero_twin() {
    let Ok(mut renderer) = support::headless_renderer() else {
        eprintln!("skipping (headless WGPU init failed)");
        return;
    };
    const SWITCH: &str = "CRANPOSE_ABLATE";
    let dispersive = || variants_with_dispersion(LIQUID_GLASS_WGSL, 1.0);
    let base = capture(&mut renderer, &dispersive(), 1.0);
    cranpose_core::debug_toggles::set_debug_toggle(SWITCH, Some("glass_dispersion"));
    let forced = capture(&mut renderer, &dispersive(), 1.0);
    cranpose_core::debug_toggles::set_debug_toggle(SWITCH, None);
    let twin = capture(
        &mut renderer,
        &variants_with_dispersion(LIQUID_GLASS_WGSL, 0.0),
        1.0,
    );
    let restored = capture(&mut renderer, &dispersive(), 1.0);

    let removed = support::differing_pixels(FRAME_WIDTH, &base.pixels, &forced.pixels);
    assert!(
        !removed.is_empty(),
        "`glass_dispersion` must remove the chromatic split of a dispersion 1.0 lens"
    );
    let off_by = support::differing_pixels(FRAME_WIDTH, &forced.pixels, &twin.pixels);
    assert!(
        off_by.is_empty(),
        "the forced GLASS_DISPERSION_OFF must render the bytes of the same lens with dispersion 0; a difference means the shader reads the dispersion slot outside its fold: {}",
        support::describe_differing(&off_by)
    );
    assert_eq!(
        restored.pixels, base.pixels,
        "clearing the switch must return the dispersive pipeline"
    );
}

#[test]
fn coincident_dispersion_rays_preserve_the_optical_transition() {
    let mut renderer = support::headless_renderer().expect("headless renderer");
    let colors = LiquidColors::dark(Color::from_rgb_u8(120, 140, 255));
    for dispersion in [0.2, 1.0, 2.0] {
        for depth in [0.04, 0.58, 1.2] {
            for scale in [1.0, 1.5] {
                assert_matches_reference(
                    &mut renderer,
                    &format!("dispersion {dispersion}, depth {depth}, scale {scale}"),
                    |source| {
                        let mut children = backdrop();
                        let effect =
                            card_glass_with_dispersion(LiquidShape::RoundedRect(18.0), dispersion)
                                .refraction_depth(depth)
                                .backdrop_effect(&colors, scale, GlassDynamics::default());
                        children.push(glass_layer(
                            rect(24.25, 20.5, 300.0, 200.0),
                            effect,
                            1.0,
                            Vec::new(),
                            source,
                        ));
                        support::page_graph(FRAME_WIDTH, FRAME_HEIGHT, children)
                    },
                    scale,
                );
            }
        }
    }
}
