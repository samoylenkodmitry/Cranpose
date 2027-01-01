use cranpose_render_common::graph::{
    DrawRunNode, LayerNode, PrimitivePhase, ProjectiveTransform, RenderNode,
};
use cranpose_ui_graphics::{
    Brush, Color, ColorFilter, CommandRecording, CompositingStrategy, DrawScope, DrawScopeDefault,
    GraphicsLayer, LayerShape, Rect, RoundedCornerShape, Size,
};
use support::{page_graph, solid_rect};

use crate::{shared_test_support, support};

const HEIGHT: u32 = 24;
const CELL: u32 = 24;
const FILL: Color = Color(0.8, 0.6, 0.9, 1.0);

fn rect(x: f32, width: f32, height: f32) -> Rect {
    Rect {
        x,
        y: 0.0,
        width,
        height,
    }
}

fn faded(alpha: f32) -> GraphicsLayer {
    GraphicsLayer {
        alpha,
        compositing_strategy: CompositingStrategy::ModulateAlpha,
        ..GraphicsLayer::default()
    }
}

fn tinted(red: f32, green: f32) -> GraphicsLayer {
    GraphicsLayer {
        color_filter: Some(ColorFilter::modulate(Color(red, green, 1.0, 1.0))),
        ..GraphicsLayer::default()
    }
}

fn rounded(radius: f32) -> GraphicsLayer {
    GraphicsLayer {
        clip: true,
        shape: LayerShape::Rounded(RoundedCornerShape::uniform(radius)),
        ..GraphicsLayer::default()
    }
}

// Layers by the column they stand in. Each differs from the one before it in one
// thing that its run carries: its place alone, the alpha, the colour filter, the
// rect of a clip or its radius. The last layer of a column covers the others.
// The records of a gradient do not carry its offset, so the run after it cannot
// share its placement.
fn layers() -> Vec<(u32, GraphicsLayer, Brush)> {
    let solid = |column, layer| (column, layer, Brush::solid(FILL));
    let gradient = Brush::linear_gradient(vec![FILL, Color::WHITE]);
    vec![
        solid(0, GraphicsLayer::default()),
        solid(1, GraphicsLayer::default()),
        solid(2, faded(0.5)),
        solid(3, faded(0.25)),
        solid(4, tinted(1.0, 0.25)),
        solid(5, tinted(0.25, 1.0)),
        solid(6, rounded(4.0)),
        solid(7, rounded(4.0)),
        solid(8, rounded(9.0)),
        solid(8, rounded(4.0)),
        (9, faded(0.5), gradient),
        solid(10, faded(0.5)),
    ]
}

fn cell((column, layer, brush): &(u32, GraphicsLayer, Brush)) -> RenderNode {
    let mut recording = CommandRecording::default();
    let mut fill = DrawScopeDefault::new(Size::new(20.0, 20.0), &mut recording);
    fill.draw_rect(brush.clone());
    RenderNode::Layer(Box::new(LayerNode {
        translated_content_context: true,
        ..shared_test_support::layer_node(
            rect(0.0, 20.0, 20.0),
            ProjectiveTransform::translation((column * CELL) as f32 + 2.0, 2.0),
            layer.clone(),
            vec![RenderNode::DrawRun(DrawRunNode::new(
                PrimitivePhase::BeforeChildren,
                fill.into_primitives(),
            ))],
        )
    }))
}

// A run takes the paint and the clip of its own layer, not of a run near it.
#[test]
fn runs_side_by_side_draw_as_each_draws_alone() {
    let layers = layers();
    let columns = layers.iter().map(|(column, ..)| column + 1).max();
    let width = CELL * columns.expect("there are layers");
    let mut renderer = support::headless_renderer().expect("headless renderer");
    let mut draw = |layers: &[(u32, GraphicsLayer, Brush)]| {
        let page = solid_rect(rect(0.0, width as f32, HEIGHT as f32), Color::WHITE);
        let cells = layers.iter().map(cell);
        let graph = page_graph(width, HEIGHT, std::iter::once(page).chain(cells).collect());
        support::capture_graph_settled(&mut renderer, &graph, width, HEIGHT).pixels
    };
    let together = draw(&layers);
    for (at, (column, ..)) in layers.iter().enumerate() {
        if layers[at + 1..].iter().any(|(after, ..)| after == column) {
            continue;
        }
        let alone = draw(&layers[at..=at]);
        for y in 0..HEIGHT {
            let from = ((y * width + column * CELL) * 4) as usize;
            let row = from..from + CELL as usize * 4;
            assert_eq!(
                together[row.clone()],
                alone[row],
                "column {column}, row {y}"
            );
        }
    }
}
