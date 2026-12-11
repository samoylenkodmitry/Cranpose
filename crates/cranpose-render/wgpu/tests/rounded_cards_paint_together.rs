// Rounded layers that no clip above cuts, drawn in place side by side, paint
// their shapes in as many draws as one of them: the shape stage tests each
// rounding whole, so their runs take no scissor of their own. At whole
// pixels they draw the pixels their surfaces would; at fractional places,
// where a surface would move them to whole pixels, they colour no pixel
// outside their bounds.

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

// Where the cards sit: the first card's origin and the step to the next
// column and row.
struct Grid {
    origin: [f32; 2],
    step: [f32; 2],
}

const WHOLE: Grid = Grid {
    origin: [10.0, 20.0],
    step: [46.0, 40.0],
};
const FRACTIONAL: Grid = Grid {
    origin: [10.25, 20.5],
    step: [46.5, 40.0],
};

impl Grid {
    fn origin(&self, index: usize) -> [f32; 2] {
        let (column, row) = (index as f32, (index % 2) as f32);
        [
            self.origin[0] + column * self.step[0],
            self.origin[1] + row * self.step[1],
        ]
    }

    // Whether the pixel at `x`, `y` shares any area with card `index`.
    fn touches(&self, index: usize, x: usize, y: usize) -> bool {
        let [left, top] = self.origin(index);
        let (x, y) = (x as f32, y as f32);
        x + 1.0 > left && x < left + CARD.width && y + 1.0 > top && y < top + CARD.height
    }
}

// A card: a fill reaching its corners and a bar inside.
fn card(grid: &Grid, index: usize, offscreen: bool) -> RenderNode {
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
    let [x, y] = grid.origin(index);
    RenderNode::Layer(Box::new(shared_test_support::layer_node(
        CARD,
        ProjectiveTransform::translation(x, y),
        layer,
        vec![
            solid_rect(CARD, Color(0.95, 0.95, 0.98, 1.0)),
            solid_rect(bar, Color(0.2, 0.45, 0.9, 1.0)),
        ],
    )))
}

fn cards(grid: &Grid, count: usize, offscreen: bool) -> LayerNode {
    let page = Rect {
        x: 0.0,
        y: 0.0,
        width: WIDTH as f32,
        height: HEIGHT as f32,
    };
    let mut children = vec![solid_rect(page, Color(0.85, 0.86, 0.88, 1.0))];
    children.extend((0..count).map(|index| card(grid, index, offscreen)));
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

fn renderer() -> Option<support::LockedRenderer> {
    support::headless_renderer()
        .inspect_err(|err| eprintln!("skipping rounded cards: {err}"))
        .ok()
}

#[test]
fn rounded_cards_in_place_paint_their_shapes_together() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let (_, one, _) = render(&mut renderer, &cards(&WHOLE, 1, false));
    let (in_place, four, isolated) = render(&mut renderer, &cards(&WHOLE, 4, false));
    let (surfaces, _, surfaced) = render(&mut renderer, &cards(&WHOLE, 4, true));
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

#[test]
fn rounded_cards_at_fractional_places_paint_together_within_their_bounds() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let (page, _, _) = render(&mut renderer, &cards(&FRACTIONAL, 0, false));
    let (_, one, _) = render(&mut renderer, &cards(&FRACTIONAL, 1, false));
    let (in_place, four, isolated) = render(&mut renderer, &cards(&FRACTIONAL, 4, false));
    assert_eq!(isolated, 0, "the cards draw in place");
    assert_eq!(
        four, one,
        "four rounded cards paint their shapes in as many draws as one"
    );
    let outside: Vec<_> = support::differing_pixels(WIDTH, &in_place, &page)
        .into_iter()
        .filter(|(x, y, _, _)| !(0..4).any(|index| FRACTIONAL.touches(index, *x, *y)))
        .collect();
    assert!(
        outside.is_empty(),
        "the cards colour no pixel outside their bounds: {}",
        support::describe_differing(&outside)
    );
}
