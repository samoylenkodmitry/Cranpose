// Rounded layers that no clip above cuts, drawn in place side by side, paint
// their shapes in as many draws as one of them: the shape stage tests each
// rounding whole, so their runs take no scissor of their own. They draw the
// pixels their surfaces would.

use cranpose_render_common::graph::{LayerNode, ProjectiveTransform, RenderNode};
use cranpose_ui_graphics::{
    Color, CompositingStrategy, GraphicsLayer, LayerShape, Rect, RoundedCornerShape,
};
use support::{page_graph, solid_rect};

use crate::{shared_test_support, support};

const WIDTH: u32 = 200;
const HEIGHT: u32 = 120;
const CARD: Rect = Rect {
    x: 0.0,
    y: 0.0,
    width: 40.0,
    height: 30.0,
};
const RADIUS: f32 = 8.0;
// A surface holds its layer in 8 bits before it is composited, so an edge
// pixel drawn through one is rounded once more than drawn in place.
const SURFACE_ROUNDING: u8 = 1;

// A card at a fractional place: a fill reaching its corners and a bar inside.
fn card(index: usize, offscreen: bool) -> RenderNode {
    let layer = GraphicsLayer {
        clip: true,
        shape: LayerShape::Rounded(RoundedCornerShape::uniform(RADIUS)),
        compositing_strategy: if offscreen {
            CompositingStrategy::Offscreen
        } else {
            CompositingStrategy::Auto
        },
        ..GraphicsLayer::default()
    };
    let bar = Rect {
        x: 6.0,
        y: 12.0,
        width: 28.0,
        height: 6.0,
    };
    let (column, row) = (index as f32, (index % 2) as f32);
    RenderNode::Layer(Box::new(shared_test_support::layer_node(
        CARD,
        ProjectiveTransform::translation(10.25 + column * 46.5, 20.5 + row * 40.0),
        layer,
        vec![
            solid_rect(CARD, Color(0.95, 0.95, 0.98, 1.0)),
            solid_rect(bar, Color(0.2, 0.45, 0.9, 1.0)),
        ],
    )))
}

fn cards(count: usize, offscreen: bool) -> LayerNode {
    let page = Rect {
        x: 0.0,
        y: 0.0,
        width: WIDTH as f32,
        height: HEIGHT as f32,
    };
    let mut children = vec![solid_rect(page, Color(0.85, 0.86, 0.88, 1.0))];
    children.extend((0..count).map(|index| card(index, offscreen)));
    page_graph(WIDTH, HEIGHT, children)
}

// The pixels of `graph`, its shape draws and the layers it isolated.
fn render(renderer: &mut support::LockedRenderer, graph: &LayerNode) -> (Vec<u8>, u32, u32) {
    let captured = support::capture_settled(renderer, |renderer| {
        support::capture_graph_with_scale(renderer, graph, WIDTH, HEIGHT, 1.0)
    });
    let stats = renderer.last_frame_stats().expect("frame statistics");
    (
        captured.pixels,
        stats.shape_passes,
        stats.isolated_layer_renders,
    )
}

#[test]
fn rounded_cards_in_place_paint_their_shapes_together() {
    let mut renderer = match support::headless_renderer() {
        Ok(renderer) => renderer,
        Err(err) => {
            eprintln!("skipping rounded cards: {err}");
            return;
        }
    };
    let (_, one, _) = render(&mut renderer, &cards(1, false));
    let (in_place, four, isolated) = render(&mut renderer, &cards(4, false));
    let (surfaces, _, surfaced) = render(&mut renderer, &cards(4, true));
    assert_eq!(
        (isolated, surfaced),
        (0, 4),
        "in place, then through surfaces"
    );
    assert_eq!(
        four, one,
        "four rounded cards paint their shapes in as many draws as one"
    );
    let differing = support::pixels_differing_beyond(WIDTH, &in_place, &surfaces, SURFACE_ROUNDING);
    assert!(
        differing.is_empty(),
        "the cards take their clips' coverage as their surfaces' masks do: {}",
        support::describe_differing(&differing)
    );
}
