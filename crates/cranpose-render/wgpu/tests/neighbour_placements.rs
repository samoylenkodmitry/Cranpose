// Two layers drawn one after the other at the same place differ in one part of
// their clip alone. The first shows its left half and the second its right one,
// so each half has to look as it does without the neighbour.

use cranpose_render_common::graph::{LayerNode, ProjectiveTransform, RenderNode};
use cranpose_ui_graphics::{Color, GraphicsLayer, LayerShape, Rect, RoundedCornerShape};
use support::{page_graph, solid_rect};

use crate::{shared_test_support, support};

const WIDTH: u32 = 96;
const HEIGHT: u32 = 72;
const CARD: Rect = rect(0.0, 0.0, 60.0, 40.0);
// Between two pixels, so that a layer that snaps differs from one that does not.
const AT: [f32; 2] = [16.375, 14.4375];
// Where the left half ends on the page.
const MIDDLE: u32 = 46;

const fn rect(x: f32, y: f32, width: f32, height: f32) -> Rect {
    Rect {
        x,
        y,
        width,
        height,
    }
}

#[derive(Clone, Copy)]
struct Look {
    // `None` for a rect clip.
    radius: Option<f32>,
    // How much of the card the clip above leaves.
    above: Rect,
    snaps: bool,
}

const LOOK: Look = Look {
    radius: Some(14.0),
    above: rect(-20.0, -20.0, 100.0, 80.0),
    snaps: false,
};

const CUT: Rect = rect(-20.0, -20.0, 100.0, 47.0);

#[derive(Clone, Copy)]
enum Half {
    Left,
    Right,
}

fn clipping(shape: LayerShape) -> GraphicsLayer {
    GraphicsLayer {
        clip: true,
        shape,
        ..GraphicsLayer::default()
    }
}

// One half of the card, with fills past its edges.
fn half(look: Look, half: Half) -> RenderNode {
    let (x, color) = match half {
        Half::Left => (-6.0, Color(0.8, 0.2, 0.1, 1.0)),
        Half::Right => (30.0, Color(0.1, 0.3, 0.8, 1.0)),
    };
    let shape = look.radius.map_or(LayerShape::Rectangle, |radius| {
        LayerShape::Rounded(RoundedCornerShape::uniform(radius))
    });
    let card = LayerNode {
        translated_content_context: look.snaps,
        ..shared_test_support::layer_node(
            CARD,
            ProjectiveTransform::translation(-look.above.x, -look.above.y),
            clipping(shape),
            vec![
                solid_rect(rect(x, -6.0, 36.0, 52.0), color),
                solid_rect(rect(x + 14.0, 9.0, 8.0, 40.0), Color(0.9, 0.9, 0.3, 1.0)),
            ],
        )
    };
    let above = rect(0.0, 0.0, look.above.width, look.above.height);
    RenderNode::Layer(Box::new(shared_test_support::layer_node(
        above,
        ProjectiveTransform::translation(AT[0] + look.above.x, AT[1] + look.above.y),
        clipping(LayerShape::Rectangle),
        vec![RenderNode::Layer(Box::new(card))],
    )))
}

fn page(halves: Vec<RenderNode>) -> LayerNode {
    let background = solid_rect(
        rect(0.0, 0.0, WIDTH as f32, HEIGHT as f32),
        Color(0.95, 0.95, 0.92, 1.0),
    );
    let children = std::iter::once(background).chain(halves).collect();
    page_graph(WIDTH, HEIGHT, children)
}

// The page's first frame and the one it settles at.
fn frames(renderer: &mut support::LockedRenderer, halves: Vec<RenderNode>) -> [Vec<u8>; 2] {
    let graph = page(halves);
    let mut capture = |renderer: &mut support::LockedRenderer| {
        support::capture_graph_with_scale(renderer, &graph, WIDTH, HEIGHT, 1.0)
    };
    let first = capture(renderer).pixels;
    [first, support::capture_settled(renderer, capture).pixels]
}

fn halves_that_differ_from_their_own_pages(
    renderer: &mut support::LockedRenderer,
    [first, second]: [Look; 2],
) -> Vec<(&'static str, usize)> {
    let left = frames(renderer, vec![half(first, Half::Left)]);
    let right = frames(renderer, vec![half(second, Half::Right)]);
    let both = frames(
        renderer,
        vec![half(first, Half::Left), half(second, Half::Right)],
    );
    let names = ["first frame", "settled"].into_iter();
    let counts = both.iter().zip(left.iter().zip(&right));
    names
        .zip(counts)
        .map(|(name, (both, (left, right)))| {
            let wrong = |(at, shown): (usize, &[u8; 4])| {
                let alone = if at as u32 % WIDTH < MIDDLE {
                    left
                } else {
                    right
                };
                alone[at * 4..at * 4 + 4] != shown[..]
            };
            let pixels = both.as_chunks::<4>().0.iter().enumerate();
            (name, pixels.filter(|pixel| wrong(*pixel)).count())
        })
        .filter(|(_, wrong)| *wrong > 0)
        .collect()
}

#[test]
fn neighbours_that_differ_in_one_part_of_their_clip_show_each_its_own() {
    let rounder = Look {
        radius: Some(5.0),
        ..LOOK
    };
    let cut = Look { above: CUT, ..LOOK };
    let snapped = Look {
        snaps: true,
        ..LOOK
    };
    let square = |look: Look| Look {
        radius: None,
        ..look
    };
    let pairs = [
        ("the rounding", LOOK, rounder),
        ("the clip of a rounded card", LOOK, cut),
        ("the clip of a square card", square(LOOK), square(cut)),
        ("the flag of a rounding", LOOK, square(LOOK)),
        ("the flag of a snap", LOOK, snapped),
        ("the flag of a snap, square", square(LOOK), square(snapped)),
    ];
    let renderer = &mut support::headless_renderer().expect("headless renderer");
    for (part, one, other) in pairs {
        for looks in [[one, other], [other, one]] {
            let wrong = halves_that_differ_from_their_own_pages(renderer, looks);
            assert!(wrong.is_empty(), "a pair that differs in {part}: {wrong:?}");
        }
    }
}
