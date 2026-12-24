//! A glass that takes on another look draws with the programs of its last
//! frame until its own land: it keeps its picture and only the new feature
//! comes later.

use cranpose_core::NodeId;
use cranpose_liquid::{Glass, GlassDynamics, GlassMorph, LiquidColors};
use cranpose_render_common::{
    Renderer,
    graph::{LayerNode, ProjectiveTransform, RenderNode},
};
use cranpose_render_wgpu::CapturedFrame;
use cranpose_ui_graphics::{
    Color, GraphicsLayer, RUNTIME_SHADER_PRELUDE_WGSL, Rect, RenderEffect, RuntimeShader,
    ShaderPlaceholder, SubstrateSpec,
};

use crate::{shared_test_support, support};

const SIZE: u32 = 48;
const PANE: Rect = Rect {
    x: 4.0,
    y: 4.0,
    width: 16.0,
    height: 16.0,
};
const OTHER_PANE: Rect = Rect { x: 26.0, ..PANE };
const TINT: [u8; 4] = [255, 0, 0, 255];
const REST: [u8; 4] = [0, 0, 255, 255];
const RAISED: [u8; 4] = [0, 255, 255, 255];

/// How a pane looks: green comes with the raised uniform unless the program
/// has the feature folded away, blue with the uniform of the body unless the
/// program fixes the body.
#[derive(Clone, Copy)]
struct Look {
    raised: bool,
    folds: &'static [(&'static str, f64)],
}

const AT_REST: Look = Look {
    raised: false,
    folds: &[("RAISE_OFF", 1.0)],
};
const PRESSED: Look = Look {
    raised: true,
    folds: &[],
};

fn glass(tag: &str, look: Look) -> RenderEffect {
    let mut shader = RuntimeShader::new(&format!(
        "{RUNTIME_SHADER_PRELUDE_WGSL}
         // {tag} {}
         override RAISE_OFF: i32 = 0;
         override MODE: i32 = 0;
         @fragment fn effect_fs(input: VertexOutput) -> @location(0) vec4<f32> {{
             let raised = select(u[0].x, 0.0, RAISE_OFF == 1);
             return vec4<f32>(0.0, raised, select(1.0, 0.0, MODE == 2), 1.0);
         }}",
        std::process::id()
    ));
    shader.set_placeholder(Some(ShaderPlaceholder {
        color: Color(1.0, 0.0, 0.0, 1.0),
        shape: None,
    }));
    shader.set_float(0, f32::from(u8::from(look.raised)));
    for (name, value) in look.folds {
        shader.set_override(name, *value);
    }
    shader.set_specialization_exact(true);
    RenderEffect::runtime_shader(shader)
}

fn page(panes: &[(usize, Rect, RenderEffect)]) -> LayerNode {
    let full = Rect {
        x: 0.0,
        y: 0.0,
        width: SIZE as f32,
        height: SIZE as f32,
    };
    page_over(vec![support::solid_rect(full, Color::WHITE)], panes)
}

fn page_over(mut nodes: Vec<RenderNode>, panes: &[(usize, Rect, RenderEffect)]) -> LayerNode {
    for (node, place, effect) in panes {
        let mut pane = shared_test_support::layer_node(
            Rect {
                x: 0.0,
                y: 0.0,
                ..*place
            },
            ProjectiveTransform::translation(place.x, place.y),
            GraphicsLayer {
                backdrop_effect: Some(effect.clone()),
                ..GraphicsLayer::default()
            },
            Vec::new(),
        );
        pane.node_id = Some(NodeId(*node));
        nodes.push(RenderNode::Layer(Box::new(pane)));
    }
    support::page_graph(SIZE, SIZE, nodes)
}

fn color_in(frame: &CapturedFrame, place: Rect) -> [u8; 4] {
    let mut colors = support::region_pixels(frame, place)
        .as_chunks::<4>()
        .0
        .to_vec();
    colors.dedup();
    assert_eq!(colors.len(), 1, "a pane has one color: {colors:?}");
    colors[0]
}

/// The first frame of `after` on a renderer that has settled on `before`, whose
/// pipelines compile in the background.
fn first_frame_after(
    before: &LayerNode,
    after: &LayerNode,
) -> (support::LockedRenderer, CapturedFrame) {
    let mut renderer = support::headless_renderer_compiling_in_background().expect("GPU required");
    support::capture_graph_settled(&mut renderer, before, SIZE, SIZE);
    support::wait_for_background_compiler_idle();
    let frame = support::capture_graph(&mut renderer, after, SIZE, SIZE);
    (renderer, frame)
}

fn assert_lands_on(
    renderer: &mut support::LockedRenderer,
    graph: &LayerNode,
    place: Rect,
    color: [u8; 4],
) {
    assert!(
        renderer.needs_frame_warmup(),
        "a frame with an older look asks for the frame that replaces it"
    );
    support::capture_graph_settled(renderer, graph, SIZE, SIZE);
    let landed = support::capture_graph(renderer, graph, SIZE, SIZE);
    assert_eq!(color_in(&landed, place), color, "the new look has landed");
}

#[test]
fn a_glass_keeps_its_look_until_the_program_of_a_new_feature_lands() {
    let tag = "keeps its look";
    let before = page(&[(1, PANE, glass(tag, AT_REST))]);
    let after = page(&[(1, PANE, glass(tag, PRESSED))]);
    let (mut renderer, frame) = first_frame_after(&before, &after);
    assert_eq!(color_in(&frame, PANE), REST);
    assert_lands_on(&mut renderer, &after, PANE, RAISED);
}

#[test]
fn a_feature_that_goes_is_gone_in_the_same_frame() {
    let tag = "loses its feature";
    let before = page(&[(1, PANE, glass(tag, PRESSED))]);
    let after = page(&[(1, PANE, glass(tag, AT_REST))]);
    let (mut renderer, frame) = first_frame_after(&before, &after);
    assert_eq!(color_in(&frame, PANE), REST);
    assert_lands_on(&mut renderer, &after, PANE, REST);
}

#[test]
fn a_glass_takes_no_program_that_fixes_another_mode() {
    let tag = "changes its mode";
    let mode = |raised, folds| glass(tag, Look { raised, folds });
    let before = page(&[(1, PANE, mode(false, &[("MODE", 1.0)]))]);
    let after = page(&[(1, PANE, mode(true, &[("MODE", 3.0)]))]);
    let (mut renderer, frame) = first_frame_after(&before, &after);
    assert_eq!(color_in(&frame, PANE), TINT);
    assert_lands_on(&mut renderer, &after, PANE, RAISED);
}

#[test]
fn a_new_glass_takes_no_program_of_another_one() {
    let tag = "comes beside another";
    let before = page(&[(1, PANE, glass(tag, AT_REST))]);
    let after = page(&[
        (1, PANE, glass(tag, AT_REST)),
        (2, OTHER_PANE, glass(tag, PRESSED)),
    ]);
    let (mut renderer, frame) = first_frame_after(&before, &after);
    assert_eq!(color_in(&frame, PANE), REST);
    assert_eq!(color_in(&frame, OTHER_PANE), TINT);
    assert_lands_on(&mut renderer, &after, OTHER_PANE, RAISED);
}

/// Two glasses turn to one program in one frame. The feature that one of them
/// already had must not vanish because the program of the other lacks it.
#[test]
fn a_glass_never_draws_with_the_last_program_of_its_neighbor() {
    let tag = "has a neighbor";
    let look = |raised, folds| glass(tag, Look { raised, folds });
    let before = page(&[
        (1, PANE, glass(tag, AT_REST)),
        (2, OTHER_PANE, look(true, &[("MODE", 1.0)])),
    ]);
    let after = page(&[
        (1, PANE, glass(tag, PRESSED)),
        (2, OTHER_PANE, glass(tag, PRESSED)),
    ]);
    let (mut renderer, frame) = first_frame_after(&before, &after);
    assert_eq!(color_in(&frame, PANE), REST);
    assert_eq!(color_in(&frame, OTHER_PANE), TINT);
    assert_lands_on(&mut renderer, &after, OTHER_PANE, RAISED);
}

/// A program finds each blurred copy of the backdrop by its place in the
/// substrates of its shader, so a look that brings one takes no older program.
#[test]
fn a_glass_takes_no_program_that_reads_other_substrates() {
    let tag = "brings a substrate";
    let before = page(&[(1, PANE, glass(tag, AT_REST))]);
    let mut blurred = glass(tag, PRESSED);
    let RenderEffect::Shader { shader } = &mut blurred else {
        panic!("one shader draws the glass");
    };
    std::sync::Arc::make_mut(shader).set_substrates(&[SubstrateSpec::Blur { radius_px: 4.0 }]);
    let after = page(&[(1, PANE, blurred)]);
    let (mut renderer, frame) = first_frame_after(&before, &after);
    assert_eq!(color_in(&frame, PANE), TINT);
    assert_lands_on(&mut renderer, &after, PANE, RAISED);
}

/// The lens of a tab bar meets the accessory beside the bar: the lens without
/// the accessory's shape stands in until the program of both lands.
#[test]
fn a_lens_that_meets_a_shape_draws_without_it_until_both_land() {
    let place = Rect {
        x: 4.0,
        y: 4.0,
        width: 40.0,
        height: 40.0,
    };
    let lens = |shapes: Vec<(f32, f32, f32, f32, f32)>| {
        let dynamics = GlassDynamics {
            activity: Some(1.0),
            morph: Some(GlassMorph {
                shapes,
                glue: 4.0,
                ..support::morphing_lens_dynamics(place, (12.0, 20.0, 16.0, 16.0, -1.0))
                    .morph
                    .expect("a lens has a morph")
            }),
            ..GlassDynamics::default()
        };
        let colors = LiquidColors::dark(Color::BLUE);
        let glass = Glass::regular()
            .blur_radius(0.0)
            .shadow(false)
            .no_clip()
            .backdrop_effect(&colors, 1.0, dynamics);
        let stripes = (0..SIZE / 4).map(|index| {
            let stripe = Rect {
                x: index as f32 * 4.0,
                y: 0.0,
                width: 4.0,
                height: SIZE as f32,
            };
            let color = [Color::WHITE, Color::RED, Color::BLACK][index as usize % 3];
            support::solid_rect(stripe, color)
        });
        page_over(stripes.collect(), &[(1, place, glass)])
    };
    let alone = lens(Vec::new());
    let meeting = lens(vec![(30.0, 20.0, 14.0, 14.0, -1.0)]);
    let mut renderer = support::headless_renderer_compiling_in_background().expect("GPU required");
    let before = support::capture_graph_settled(&mut renderer, &alone, SIZE, SIZE).pixels;
    support::wait_for_background_compiler_idle();
    let first = support::capture_graph(&mut renderer, &meeting, SIZE, SIZE).pixels;
    assert!(first == before, "the lens keeps its picture");
    assert!(renderer.needs_frame_warmup(), "the shape is still to come");
    let landed = support::capture_graph_settled(&mut renderer, &meeting, SIZE, SIZE).pixels;
    drop(renderer);
    assert!(landed != before, "the shape comes with its program");
}
