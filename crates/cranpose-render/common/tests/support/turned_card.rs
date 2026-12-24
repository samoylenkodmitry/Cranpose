// A card that its own layer turns or mirrors looks like the same card in a
// larger layer around it that does: the round corners turn, and the shadow is
// the one of the turned card. Each renderer runs this check through its own
// frames.

use std::{cell::Cell, f32::consts::PI, rc::Rc};

use cranpose_app_shell::AppShell;
use cranpose_core::{MutableState, location_key, rememberMutableStateOf};
use cranpose_render_common::Renderer;
use cranpose_ui::{Box, BoxSpec, Color, Modifier};
use cranpose_ui_graphics::{GraphicsLayer, LayerShape, RoundedCornerShape};

pub(crate) const WIDTH: u32 = 520;
pub(crate) const HEIGHT: u32 = 420;

// The size of the card, the radius of its corners and its middle.
const CARD: (f32, f32) = (160.0, 100.0);
const RADIUS: f32 = 24.0;
const ELEVATION: f32 = 24.0;
const MIDDLE: (f32, f32) = (200.0, 220.0);
// How far the layer around the card reaches past it.
const REACH: f32 = 100.0;
// How far from the card's edge each way blends its pixels as it does: the
// pixels of a turned picture mix those of its own around them.
const EDGE: f32 = 3.0;
// How far a channel may lie off elsewhere.
const TOLERANCE: u8 = 3;

// What the card shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Content {
    // Its background, which has round corners itself.
    RoundFill,
    // Another fill over it, square, which only the card's round clip cuts.
    SquareFill,
}

// Which layer the transform belongs to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Turner {
    Card,
    LayerAround,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Turned {
    // The scales on x and on y.
    pub scale: (f32, f32),
    // The turn, in degrees.
    pub turn: f32,
    pub by: Turner,
    // Where the page around the card ends on x, which cuts what reaches past it.
    pub page: f32,
}

impl Turned {
    fn layer(self, by: Turner) -> GraphicsLayer {
        if self.by != by {
            return GraphicsLayer::default();
        }
        GraphicsLayer {
            scale_x: self.scale.0,
            scale_y: self.scale.1,
            rotation_z: self.turn,
            ..Default::default()
        }
    }

    // How far the pixel at `x`, `y` lies outside the card.
    fn outside_card(self, x: usize, y: usize) -> f32 {
        let (x, y) = (x as f32 + 0.5 - MIDDLE.0, y as f32 + 0.5 - MIDDLE.1);
        let (sin, cos) = (self.turn * PI / 180.0).sin_cos();
        let across = (x * cos + y * sin).abs() - 0.5 * CARD.0 * self.scale.0.abs();
        let down = (y * cos - x * sin).abs() - 0.5 * CARD.1 * self.scale.1.abs();
        let radius = RADIUS * self.scale.0.abs();
        let (across, down) = (across + radius, down + radius);
        across.max(0.0).hypot(down.max(0.0)) + across.max(down).min(0.0) - radius
    }
}

#[expect(non_snake_case, reason = "a composable")]
fn CardInLayer(shown: MutableState<Turned>, content: Content) {
    let layer = Modifier::empty()
        .offset(
            MIDDLE.0 - 0.5 * CARD.0 - REACH,
            MIDDLE.1 - 0.5 * CARD.1 - REACH,
        )
        .size_points(CARD.0 + 2.0 * REACH, CARD.1 + 2.0 * REACH)
        .graphics_layer(move || shown.value().layer(Turner::LayerAround));
    Box(layer, BoxSpec::default(), move || {
        Box(
            Modifier::empty()
                .offset(REACH, REACH)
                .size_points(CARD.0, CARD.1)
                .graphics_layer(move || shown.value().layer(Turner::Card))
                .rounded_corners(RADIUS)
                .shadow_with(
                    ELEVATION,
                    LayerShape::Rounded(RoundedCornerShape::uniform(RADIUS)),
                    true,
                    Color::BLACK,
                    Color::BLACK,
                )
                .background(Color::from_rgb_u8(240, 200, 90)),
            BoxSpec::default(),
            move || {
                if content == Content::SquareFill {
                    Box(
                        Modifier::empty()
                            .fill_max_size()
                            .background(Color::from_rgb_u8(40, 90, 160)),
                        BoxSpec::default(),
                        || {},
                    );
                }
            },
        );
    });
}

// A window with the card, and the state that says how it is turned.
pub(crate) fn window<R: Renderer>(
    renderer: R,
    content: Content,
    first: Turned,
) -> (AppShell<R>, MutableState<Turned>)
where
    R::Error: std::fmt::Debug,
{
    let installed: Rc<Cell<Option<MutableState<Turned>>>> = Rc::default();
    let install = Rc::clone(&installed);
    let mut shell = AppShell::new_with_size(
        renderer,
        location_key(file!(), line!(), column!()),
        move || {
            let shown = rememberMutableStateOf(|| first);
            install.set(Some(shown));
            Box(
                Modifier::empty().fill_max_size().background(Color::WHITE),
                BoxSpec::default(),
                move || {
                    // The page keeps its width, which would limit the card's.
                    let left = shown.value().page - WIDTH as f32;
                    Box(
                        Modifier::empty()
                            .offset(left, 0.0)
                            .fill_max_size()
                            .clip_to_bounds(),
                        BoxSpec::default(),
                        move || {
                            Box(
                                Modifier::empty().offset(-left, 0.0).fill_max_size(),
                                BoxSpec::default(),
                                move || CardInLayer(shown, content),
                            );
                        },
                    );
                },
            );
        },
        (WIDTH, HEIGHT),
        (WIDTH as f32, HEIGHT as f32),
    );
    shell.update();
    let shown = installed.get().expect("the card was composed");
    (shell, shown)
}

// Draws the card as it is told to.
fn pictures<R: Renderer>(
    renderer: R,
    content: Content,
    picture: impl Fn(&mut AppShell<R>) -> Vec<u8>,
) -> impl FnMut(Turned) -> Vec<u8>
where
    R::Error: std::fmt::Debug,
{
    let first = Turned {
        scale: (1.0, 1.0),
        turn: 0.0,
        by: Turner::Card,
        page: WIDTH as f32,
    };
    let (mut shell, shown) = window(renderer, content, first);
    move |turned| {
        shown.set(turned);
        shell.update();
        shell.update();
        picture(&mut shell)
    }
}

// A page that ends within the shadow or within the card shows the same part of
// both as a page that holds them whole.
pub(crate) fn a_page_cuts_the_turned_card_and_its_shadow<R: Renderer>(
    renderer: R,
    picture: impl Fn(&mut AppShell<R>) -> Vec<u8>,
) where
    R::Error: std::fmt::Debug,
{
    let mut drawn = pictures(renderer, Content::RoundFill, picture);
    let turned = |page: f32| Turned {
        scale: (1.0, 1.0),
        turn: 30.0,
        by: Turner::Card,
        page,
    };
    let whole = drawn(turned(WIDTH as f32));
    for page in [110, 200, 300] {
        let cut = drawn(turned(page as f32));
        let pixels = cut.as_chunks::<4>().0.iter().zip(whole.as_chunks::<4>().0);
        for (index, (cut, whole)) in pixels.enumerate() {
            let (x, y) = (index % WIDTH as usize, index / WIDTH as usize);
            let expected = if x < page { *whole } else { [255; 4] };
            let apart = cut.iter().zip(expected).map(|(a, b)| a.abs_diff(b)).max();
            assert!(
                apart <= Some(1),
                "a page {page} wide shows {cut:?} and not {expected:?} at ({x}, {y})"
            );
        }
    }
}

pub(crate) fn turned_card_looks_as_in_a_turned_layer<R: Renderer>(
    renderer: R,
    content: Content,
    picture: impl Fn(&mut AppShell<R>) -> Vec<u8>,
) where
    R::Error: std::fmt::Debug,
{
    let turns = [
        ((1.0, 1.0), 30.0),
        ((1.0, 1.0), 90.0),
        ((1.0, 1.0), 150.0),
        ((-1.0, 1.0), 0.0),
        ((1.0, -1.0), 0.0),
        ((-1.0, 1.0), 30.0),
        ((1.25, 1.25), 200.0),
    ];
    let mut drawn = pictures(renderer, content, picture);
    for (scale, turn) in turns {
        let by = |by| Turned {
            scale,
            turn,
            by,
            page: WIDTH as f32,
        };
        let own = drawn(by(Turner::Card));
        let around = drawn(by(Turner::LayerAround));
        let worst = own
            .as_chunks::<4>()
            .0
            .iter()
            .zip(around.as_chunks::<4>().0)
            .enumerate()
            .map(|(index, (own, around))| {
                let (x, y) = (index % WIDTH as usize, index / WIDTH as usize);
                let apart = own.iter().zip(around).map(|(a, b)| a.abs_diff(*b)).max();
                (apart.unwrap_or_default(), x, y)
            })
            .filter(|&(_, x, y)| by(Turner::Card).outside_card(x, y).abs() > EDGE)
            .max();
        let (apart, x, y) = worst.expect("the picture has pixels");
        assert!(
            apart <= TOLERANCE,
            "a card with a {content:?}, scaled by {scale:?} and turned by {turn} in its own layer \
             is {apart} off the card in a layer around it at ({x}, {y})"
        );
    }
}
