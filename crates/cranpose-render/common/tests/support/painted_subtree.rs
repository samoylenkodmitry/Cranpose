// A layer's alpha and color filter fall on all that it draws in place: its own
// draws, plain nodes, child layers, their shadows and what they isolate. A page
// under such a layer looks as the same page whose colors took the paint before.
// Each renderer runs these checks through its own frames.

use std::{cell::RefCell, rc::Rc};

use cranpose_core::{MutableState, rememberMutableStateOf};
use cranpose_ui::{Box, BoxSpec, Column, ColumnSpec, Modifier};
use cranpose_ui_graphics::{
    Brush, Color, ColorFilter, CompositingStrategy, DrawScope, GraphicsLayer, LayerShape, Point,
    Rect, RoundedCornerShape,
};

use super::filtered_word::{FilteredFrames, HEIGHT, WIDTH, swap_red_green};

const RED: Color = Color(0.8, 0.2, 0.1, 1.0);
const GREEN: Color = Color(0.2, 0.8, 0.1, 1.0);

// Where the page's paint is applied: by the layer around it, or by hand to each
// color.
#[derive(Clone, Copy, PartialEq)]
enum Painted {
    ByParent,
    ByHand,
}

#[derive(Clone, Copy, PartialEq)]
enum Paint {
    None,
    SwapRedGreen,
    MixChannels,
    Half,
}

// Each channel of the result takes weights of its own from each channel of the
// color, so a matrix read by the wrong side or in another order shows.
fn mix_channels() -> ColorFilter {
    #[rustfmt::skip]
    let matrix = [
        0.6, 0.3, 0.1, 0.0, 0.0,
        0.1, 0.2, 0.5, 0.0, 0.0,
        0.2, 0.4, 0.3, 0.0, 0.0,
        0.0, 0.0, 0.0, 1.0, 0.0,
    ];
    ColorFilter::matrix(matrix)
}

impl Paint {
    fn layer(self) -> GraphicsLayer {
        match self {
            Self::None => GraphicsLayer::default(),
            Self::SwapRedGreen => GraphicsLayer {
                color_filter: Some(swap_red_green()),
                ..Default::default()
            },
            Self::MixChannels => GraphicsLayer {
                color_filter: Some(mix_channels()),
                ..Default::default()
            },
            Self::Half => GraphicsLayer {
                alpha: 0.5,
                compositing_strategy: CompositingStrategy::ModulateAlpha,
                ..Default::default()
            },
        }
    }

    fn color(self, color: Color) -> Color {
        match self {
            Self::None => color,
            Self::SwapRedGreen => Color(color.1, color.0, color.2, color.3),
            Self::MixChannels => {
                let [red, green, blue, alpha] =
                    mix_channels().apply_rgba([color.0, color.1, color.2, color.3]);
                Color(red, green, blue, alpha)
            }
            Self::Half => color.with_alpha(color.a() * 0.5),
        }
    }
}

struct Page<F> {
    frames: F,
    paint: MutableState<Paint>,
}

impl<F: FilteredFrames> Page<F> {
    fn new(painted: Painted) -> Self {
        let captured: Rc<RefCell<Option<MutableState<Paint>>>> = Rc::default();
        let content = Rc::clone(&captured);
        let frames = F::compose(move || {
            let state = rememberMutableStateOf(|| Paint::None);
            *content.borrow_mut() = Some(state);
            let around = move || match painted {
                Painted::ByParent => state.value().layer(),
                Painted::ByHand => GraphicsLayer::default(),
            };
            let by_hand = match painted {
                Painted::ByParent => Paint::None,
                Painted::ByHand => state.value(),
            };
            Box(
                Modifier::empty()
                    .size_points(WIDTH as f32, HEIGHT as f32)
                    .background(Color::WHITE),
                BoxSpec::default(),
                move || {
                    Column(
                        Modifier::empty().graphics_layer(around),
                        ColumnSpec::default(),
                        move || Rows(by_hand),
                    );
                },
            );
        });
        let paint = (*captured.borrow()).expect("the composition remembered the paint");
        Self { frames, paint }
    }

    fn pixels(&mut self, paint: Paint) -> Vec<u8> {
        self.paint.set(paint);
        self.frames.rgba()
    }
}

// The kinds of children that a layer draws in place, in a row.
#[expect(non_snake_case, reason = "it composes")]
fn Rows(paint: Paint) {
    let red = paint.color(RED);
    let green = paint.color(GREEN);
    let shade = paint.color(Color(0.9, 0.0, 0.0, 1.0));
    let cell = |x: f32| Modifier::empty().offset(x, 0.0).size_points(24.0, 12.0);
    // A plain node.
    Box(cell(8.0).background(red), BoxSpec::default(), || {});
    // A child layer, and one whose own filter comes first.
    Box(
        cell(40.0)
            .graphics_layer(|| GraphicsLayer {
                translation_x: 4.0,
                ..Default::default()
            })
            .background(green),
        BoxSpec::default(),
        || {},
    );
    // A child with a buffer of its own.
    Box(
        cell(80.0)
            .graphics_layer(|| GraphicsLayer {
                compositing_strategy: CompositingStrategy::Offscreen,
                ..Default::default()
            })
            .background(red),
        BoxSpec::default(),
        || {},
    );
    // A child with a shadow, and one that turns with its shadow.
    for (x, turn) in [(120.0, 0.0), (200.0, 30.0)] {
        Box(
            cell(x)
                .graphics_layer(move || GraphicsLayer {
                    shadow_elevation: 6.0,
                    ambient_shadow_color: shade,
                    spot_shadow_color: shade,
                    shape: LayerShape::Rounded(RoundedCornerShape::uniform(4.0)),
                    rotation_z: turn,
                    ..Default::default()
                })
                .background(green),
            BoxSpec::default(),
            || {},
        );
    }
    // Draws of its own that turn.
    Box(
        cell(160.0).draw_behind(move |scope| {
            scope.rotate(
                20.0,
                Point::new(12.0, 6.0),
                &mut |scope: &mut dyn DrawScope| {
                    scope.draw_rect_at(
                        Rect {
                            x: 4.0,
                            y: 2.0,
                            width: 16.0,
                            height: 8.0,
                        },
                        Brush::solid(red),
                    );
                },
            );
        }),
        BoxSpec::default(),
        || {},
    );
}

fn assert_same(label: &str, parent: &[u8], hand: &[u8], plain: &[u8]) {
    let farthest = parent
        .iter()
        .zip(hand)
        .enumerate()
        .max_by_key(|(_, (a, b))| a.abs_diff(**b))
        .expect("pixels");
    let (index, (a, b)) = farthest;
    let pixel = index as u32 / 4;
    assert!(
        a.abs_diff(*b) <= 2,
        "{label}: {a} in place of {b} at ({}, {})",
        pixel % WIDTH,
        pixel / WIDTH
    );
    assert_ne!(hand, plain, "{label}: the paint shows");
}

// The page under a painted layer against the page whose colors took the paint.
// Its paint changes while the page stays, so a kept picture of it shows here.
// One page goes before the next comes: a renderer holds its device alone.
pub(crate) fn a_layers_paint_falls_on_all_it_draws<F: FilteredFrames>() {
    let paints = [
        Paint::None,
        Paint::SwapRedGreen,
        Paint::MixChannels,
        Paint::Half,
        Paint::None,
    ];
    let [parent, hand] = [Painted::ByParent, Painted::ByHand].map(|painted| {
        let mut page = Page::<F>::new(painted);
        paints.map(|paint| page.pixels(paint))
    });
    let plain = &hand[0];
    assert_eq!(&parent[0], plain);
    assert_same("filter", &parent[1], &hand[1], plain);
    assert_same("matrix", &parent[2], &hand[2], plain);
    assert_same("alpha", &parent[3], &hand[3], plain);
    assert_eq!(&parent[4], plain, "the paint goes again");
}

// The filter of a child comes before that of its parent: red that the child
// tints green comes out gray under a parent that takes the colors away.
pub(crate) fn the_filter_of_a_child_comes_first<F: FilteredFrames>() {
    let mut frames = F::compose(|| {
        #[rustfmt::skip]
        let gray = ColorFilter::matrix([
            0.0, 1.0, 0.0, 0.0, 0.0,
            0.0, 1.0, 0.0, 0.0, 0.0,
            0.0, 1.0, 0.0, 0.0, 0.0,
            0.0, 0.0, 0.0, 1.0, 0.0,
        ]);
        let gray = move || GraphicsLayer {
            color_filter: Some(gray.clone()),
            ..Default::default()
        };
        let green = || GraphicsLayer {
            color_filter: Some(ColorFilter::tint(Color(0.0, 0.6, 0.2, 1.0))),
            ..Default::default()
        };
        Box(
            Modifier::empty().graphics_layer(gray),
            BoxSpec::default(),
            move || {
                Box(
                    Modifier::empty()
                        .graphics_layer(green)
                        .size_points(WIDTH as f32, HEIGHT as f32)
                        .background(RED),
                    BoxSpec::default(),
                    || {},
                );
            },
        );
    });
    let rgba = frames.rgba();
    let middle = ((HEIGHT / 2 * WIDTH + WIDTH / 2) * 4) as usize;
    assert_eq!(&rgba[middle..middle + 3], &[153, 153, 153]);
}
