// A column of cards, each a layer with an elevation shadow and a fill,
// paints its fills in as many shape draws as the same shadows laid down
// first under plain fills: the shadow under each card misses the fills of
// the cards before it, so it draws ahead of them and they paint with the
// next cards' fills. The column draws the pixels of that reference.

use cranpose_render_common::graph::{LayerNode, ProjectiveTransform, RenderNode};
use cranpose_ui_graphics::{Color, GraphicsLayer, Rect};
use support::{page_graph, solid_rect};

use crate::{shared_test_support, support};

const WIDTH: u32 = 160;
const HEIGHT: u32 = 236;
const CARDS: usize = 5;
const PAGE: Color = Color(0.92, 0.93, 0.95, 1.0);
const FILL: Color = Color(1.0, 1.0, 1.0, 1.0);

fn card_rect(index: usize) -> Rect {
    Rect {
        x: 16.0,
        y: 16.0 + index as f32 * 44.0,
        width: 128.0,
        height: 20.0,
    }
}

// The layer of card `index` casting its shadow, with `children`.
fn shadow_layer(index: usize, children: Vec<RenderNode>) -> RenderNode {
    let rect = card_rect(index);
    let layer = GraphicsLayer {
        shadow_elevation: 4.0,
        ambient_shadow_color: Color::BLACK,
        spot_shadow_color: Color::BLACK,
        ..GraphicsLayer::default()
    };
    RenderNode::Layer(Box::new(shared_test_support::layer_node(
        rect,
        ProjectiveTransform::identity(),
        layer,
        children,
    )))
}

fn fill(index: usize) -> RenderNode {
    let rect = card_rect(index);
    solid_rect(
        Rect {
            x: 0.0,
            y: 0.0,
            ..rect
        },
        FILL,
    )
}

fn page(children: impl Iterator<Item = RenderNode>) -> LayerNode {
    let page = Rect {
        x: 0.0,
        y: 0.0,
        width: WIDTH as f32,
        height: HEIGHT as f32,
    };
    page_graph(
        WIDTH,
        HEIGHT,
        std::iter::once(solid_rect(page, PAGE))
            .chain(children)
            .collect(),
    )
}

fn shadowed_cards() -> LayerNode {
    page((0..CARDS).map(|index| shadow_layer(index, vec![fill(index)])))
}

fn shadows_under_cards() -> LayerNode {
    let shadows = (0..CARDS).map(|index| shadow_layer(index, Vec::new()));
    let fills = (0..CARDS).map(|index| solid_rect(card_rect(index), FILL));
    page(shadows.chain(fills))
}

// The pixels of `graph` and its shape draws.
fn render(renderer: &mut support::LockedRenderer, graph: &LayerNode) -> (Vec<u8>, u32) {
    let captured = support::capture_settled(renderer, |renderer| {
        support::capture_graph_with_scale(renderer, graph, WIDTH, HEIGHT, 1.0)
    });
    let stats = renderer.last_frame_stats().expect("frame statistics");
    (captured.pixels, stats.shape_passes)
}

#[test]
fn fills_of_shadowed_cards_draw_together() {
    let mut renderer = match support::headless_renderer() {
        Ok(renderer) => renderer,
        Err(err) => {
            eprintln!("skipping shadowed card fills: {err}");
            return;
        }
    };
    let (cards, card_draws) = render(&mut renderer, &shadowed_cards());
    let (reference, reference_draws) = render(&mut renderer, &shadows_under_cards());
    assert_eq!(
        card_draws, reference_draws,
        "every card's fill joins the fills of the cards before it past its shadow"
    );
    let differing = support::differing_pixels(WIDTH, &cards, &reference);
    assert!(
        differing.is_empty(),
        "the column draws as its shadows laid first under the cards: {}",
        support::describe_differing(&differing)
    );
}
