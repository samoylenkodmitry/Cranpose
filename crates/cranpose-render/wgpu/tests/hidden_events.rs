// A glass, a blurred shadow or a layer that a later opaque fill hides draws
// nothing. A fill whose colour is a gradient between one colour and the same
// colour hides nothing, and paints the same pixels.

use cranpose_render_common::graph::{LayerNode, ProjectiveTransform, RenderNode};
use cranpose_ui_graphics::{
    BlendMode, Brush, Color, DrawPrimitive, GraphicsLayer, Rect, RenderEffect, ShadowPrimitive,
};

use crate::{
    shared_test_support,
    support::{self, ablated::rect},
};

const WIDTH: u32 = 96;
const HEIGHT: u32 = 64;
const PAGES: u32 = 60;

struct Random(u64);

impl Random {
    fn below(&mut self, end: u16) -> f32 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        let bits = u16::try_from(self.0 >> 48).expect("sixteen bits");
        f32::from(bits % end)
    }

    fn one_in(&mut self, count: u16) -> bool {
        self.below(count) == 0.0
    }

    // Its channels are 0 or 1, which a gradient gives back without rounding.
    fn color(&mut self) -> Color {
        let alpha = if self.one_in(4) { 0.5 } else { 1.0 };
        let mut channel = || self.below(2);
        Color(channel(), channel(), channel(), alpha)
    }

    // A box on whole pixels most times, now and then the whole page.
    fn area(&mut self) -> Rect {
        if self.one_in(5) {
            return rect(0.0, 0.0, WIDTH as f32, HEIGHT as f32);
        }
        let between = if self.one_in(5) { 0.5 } else { 0.0 };
        rect(
            self.below(60) + between,
            self.below(40) + between,
            8.0 + self.below(60),
            8.0 + self.below(50),
        )
    }
}

// What the colour of a fill is made of.
#[derive(Clone, Copy)]
enum Paint {
    Solid,
    Gradient,
}

impl Paint {
    fn fill(self, area: Rect, color: Color) -> RenderNode {
        let brush = match self {
            Self::Gradient if color.3 == 1.0 => Brush::linear_gradient(vec![color, color]),
            _ => Brush::solid(color),
        };
        support::brush_rect(area, brush)
    }
}

fn layer(area: Rect, graphics_layer: GraphicsLayer, children: Vec<RenderNode>) -> RenderNode {
    RenderNode::Layer(Box::new(shared_test_support::layer_node(
        rect(0.0, 0.0, area.width, area.height),
        ProjectiveTransform::translation(area.x, area.y),
        graphics_layer,
        children,
    )))
}

fn shadow(area: Rect) -> RenderNode {
    support::draw_node(
        DrawPrimitive::Shadow(ShadowPrimitive::Drop {
            shape: Box::new(DrawPrimitive::Rect {
                rect: area,
                brush: Brush::solid(Color(0.0, 0.0, 0.0, 0.7)),
                stroke: None,
            }),
            cutout: None,
            blur_radius: 3.0,
            blend_mode: BlendMode::SrcOver,
        }),
        None,
    )
}

// The page of `seed`, whose fills take `paint`.
fn page(seed: u64, paint: Paint) -> LayerNode {
    let random = &mut Random(seed);
    let mut children = vec![paint.fill(
        rect(0.0, 0.0, WIDTH as f32, HEIGHT as f32),
        Color(1.0, 1.0, 0.0, 1.0),
    )];
    for _ in 0..12 {
        let area = random.area();
        children.push(match random.below(8) {
            0.0 => shadow(area),
            1.0 => layer(
                area,
                GraphicsLayer {
                    backdrop_effect: Some(RenderEffect::blur(3.0)),
                    clip: true,
                    ..GraphicsLayer::default()
                },
                Vec::new(),
            ),
            2.0 => layer(
                area,
                GraphicsLayer {
                    render_effect: Some(RenderEffect::blur(2.0)),
                    ..GraphicsLayer::default()
                },
                vec![paint.fill(rect(2.0, 2.0, 12.0, 9.0), random.color())],
            ),
            _ => paint.fill(area, random.color()),
        });
    }
    support::page_graph(WIDTH, HEIGHT, children)
}

#[test]
fn what_a_later_opaque_fill_hides_changes_no_pixel() {
    let mut renderer = match support::headless_renderer() {
        Ok(renderer) => renderer,
        Err(err) => {
            eprintln!("skipping the hidden events: {err}");
            return;
        }
    };
    let (mut hiding, mut showing) = (0, 0);
    for seed in 0..u64::from(PAGES) {
        for scale in [1.0, 1.5] {
            let mut draw = |paint| {
                let frame = support::capture_graph_with_scale(
                    &mut renderer,
                    &page(seed, paint),
                    WIDTH,
                    HEIGHT,
                    scale,
                );
                let stats = renderer.last_frame_stats().expect("stats");
                (frame.pixels, stats.blur_pixels)
            };
            let (hidden, few) = draw(Paint::Solid);
            let (shown, many) = draw(Paint::Gradient);
            let differing = support::differing_pixels(WIDTH, &hidden, &shown);
            assert!(
                differing.is_empty(),
                "page {seed} at {scale}: {}",
                support::describe_differing(&differing)
            );
            assert!(few <= many, "page {seed} at {scale}: {few} above {many}");
            hiding += few;
            showing += many;
        }
    }
    eprintln!("hiding {hiding} showing {showing}");
    assert!(
        hiding < showing,
        "the fills hide some of {showing} blurred pixels, {hiding} are drawn"
    );
}
