//! A frame displayed through the renderer's own composition target, into a
//! swapchain image that holds a frame drawn before, or into an image that
//! comes cleared through the renderer's copy of the frame, draws only the
//! window pixels that changed since that frame, and equals the frame drawn
//! whole byte for byte. One small thing changes per frame, beside and under glass,
//! through layers, effects and shadows, over a page of still cards; the
//! damage each frame reports holds every pixel the whole frames change, and
//! a frame that moves the whole page draws the whole window.

use std::{
    cell::RefCell,
    rc::Rc,
    sync::{Arc, MutexGuard},
};

use cranpose_app_shell::AppShell;
use cranpose_core::{MutableState, NodeId, location_key, remember};
use cranpose_foundation::lazy::{LazyListScope, rememberLazyListState};
use cranpose_liquid::{Glass, GlassSurface, LiquidShape};
use cranpose_render_common::{
    Renderer,
    graph::{DrawCommandId, DrawRunNode, LayerNode, PrimitivePhase, RenderNode},
};
use cranpose_render_wgpu::{CompileHoldGuard, FrameDamage, RenderStatsSnapshot, WgpuRenderer};
use cranpose_ui::{
    Alignment, BasicText, Box, BoxSpec, Canvas, Color, Column, ColumnSpec, ContentScale,
    GraphicsLayer, Image, LayerShape, LazyColumn, LazyColumnSpec, LinearArrangement, Modifier,
    RenderEffect, Row, RowSpec, Size, Text, TextOverflow, TextStyle, composable,
    space::{Camera, Mat4, Material, Mesh, MeshSurface, Scene3d, Vec3},
    text::{SpanStyle, TextUnit},
};
use cranpose_ui_graphics::{
    BlendMode, Brush, CornerRadii, Dp, DrawPlacement, DrawPrimitive, DrawScope, DrawStyle,
    ImageBitmap, Path, Point, RUNTIME_SHADER_PRELUDE_WGSL, Rect, RoundedCornerShape, RuntimeShader,
    ShaderPlaceholder, Stroke,
};

use crate::support::{self, rect_modifier};

const WIDTH: u32 = 320;
const HEIGHT: u32 = 400;
const STEPS: u32 = 6;
/// Device pixels per logical one: whole, and a fraction that leaves edges
/// between pixels.
const SCALES: [f32; 2] = [1.0, 1.5];
/// Where the changing thing sits: over the cards and under the glass.
const SPOT: [f32; 4] = [120.0, 110.0, 24.0, 24.0];
const GLASS: [f32; 4] = [60.0, 80.0, 200.0, 100.0];
const UPPER_GLASS: [f32; 4] = [140.0, 140.0, 140.0, 90.0];
/// A spinner beside the glass, over the cards.
const SPINNER: [f32; 4] = [180.0, 10.0, 24.0, 24.0];
// The most draws of a frame that draws a card and what lies over it again.
const CARD_DRAWS: u32 = 12;
// A small 3D scene over the cards, below the glass.
const TURNING_SCENE: [f32; 4] = [100.0, 220.0, 120.0, 120.0];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scene {
    Shape,
    Arc,
    Gradient,
    Star,
    Label,
    Picture,
    TurnedLayer,
    FadedLayer,
    UnderBlur,
    UnderBlurUnderBlur,
    // Two translucent layers side by side below the glass, each holding two
    // translucent layers of its own, the second of the first changing colour
    // a step, with a blur pane over the glass at odd steps: the culled walk
    // of a frame that shows the pane meets its backdrop and walks again
    // whole, over the layers of every depth the first walk wrote.
    NestedSiblings,
    // The fills of `NestedSiblings` drawn flat, each at the alpha of both
    // its layers, with the same pane.
    FlatSiblings,
    UnderLiquidGlass,
    BlurredContent,
    Shadow,
    Appearing,
    MovedPage,
    /// A spinner turning by drawing its arc again, beside two liquid glass
    /// panes.
    Spinner,
    /// A spinner turning by its layer, beside two liquid glass panes.
    TurnedSpinner,
    /// A shape changing colour, under a blur pane that shows at
    /// [`GLASS_STEP`] only.
    GlassOnce,
    /// A spinner turning by drawing its arc again over the background
    /// alone: a page that costs less drawn whole than copied.
    BareSpinner,
    /// The spinner at the top and a caret changing at the bottom, far apart,
    /// with the two liquid glass panes between them.
    SpinnerAndCaret,
    // Ten small spots scattered over the window changing colour.
    TenSpots,
    // Thirty-four small spots changing colour, two more than the renderer
    // keeps rects for.
    ManySpots,
    // Two 3x3 boxes 148 points apart on one row: their union adds 987 pixels
    // (< RECT_COST 1024), yet their 141 px gap must keep them separate.
    ThinRowPair,
    // Adjacent tall and short boxes whose 2 px damage margins overlap in an L
    // shape in both addition orders with a 1 px overhang on the short side.
    GrazingL,
    GrazingCornerL,
    // Two overlapping keyed squares swapping order inside a box that also holds
    // a distant untouched square.
    SwappedSiblings,
    // The page moving for `MOVES` steps, then a shape changing colour over
    // the page held still.
    MovedThenStill,
    // A box moving down a pixel a step, holding a card that casts an
    // elevation shadow: the reach of the moved box is not known.
    MovedCaster,
    // A plane turning in a small 3D scene by a state its mesh surface's
    // closure reads, as a globe spins: its record lies in the scene's space,
    // whose reach is not known, so the frame may draw whole.
    TurnedSurface,
    // A fill that stays inside a clip that shrinks a step: the draw group's
    // bounds change and its draws do not.
    ShrunkClip,
    // A box that clips a child wider than it and shrinks a step: the box's
    // bounds change and its draws and its child do not.
    ShrunkParent,
    // A layer with nothing to draw, painted whole by a runtime shader whose
    // colour changes a step, as a control's stage is: the shader writes its
    // rect over the layer's empty content.
    PaintedLayer,
    // A layer with nothing to draw that replaces what lies beneath it,
    // showing every other step: its blend writes its whole surface.
    ReplacingLayer,
    // A layer painted by a shader no other test draws, at the spot from step
    // 1 on: while the shader compiles, its frames draw the placeholder.
    LateShader,
    // A lazy list of three labels whose middle one shows a number that
    // changes a step, read in its item as the demo's lazy pulse reads its
    // animation: only that label draws again.
    LazyLabel,
    // A layer painted by another shader no other test draws, at the spot
    // from the first frame on: the window's first frames draw whole with
    // its placeholder.
    EarlyShader,
    // Three window-wide boxes under a layer painted by a shader no other
    // test draws: a page that costs more drawn whole than copied, whose
    // first frames draw whole with the placeholder.
    LayeredEarlyShader,
    // A layer painted by a shader whose compile outlasts a few frames, at
    // the spot from the first frame on.
    SlowShader,
    // A pending slow shader alongside a small box whose colour changes each
    // step so every swapchain image carries stand-ins across partial frames.
    SlowShaderAndSpot,
    // A line at the top new each step, as the wall's clock is, and a cursor
    // that rests on another place of a row each step, as the wall's does.
    WallCursor,
    // Many small non-overlapping tiles covering well under two windows of
    // pixels, plus a small spot that changes colour each step.
    SparseGrid,
    // So many rows of a hundred dots each, plus that spot.
    DotRows(u32),
    // The tiles on a ground that changes colour each step.
    FadingGrid,
    // The same under a layer painted by a shader no other test draws, at the
    // spot from step 1 on.
    FadingGridUnderShader,
    // Two lines on a ground of their own at the bottom of the window, shrunk
    // to fit, under a liquid glass capsule in the bottom corner that shows
    // at one step only, as a status shows over a translated paragraph.
    StatusOverParagraph,
}

// The cut of `Scene::StatusOverParagraph`, inside the window at every scale,
// its paragraph within it, and the step its status shows at.
const CUT: [f32; 4] = [0.0, 126.0, 213.0, 140.0];
const PARAGRAPH: [f32; 4] = [0.0, 50.0, 213.0, 90.0];
const STATUS_STEP: u32 = 1;

thread_local! {
    // A light ground crossed by dark rows, as a picture of text is, drawn
    // over the whole cut.
    static CUT_PICTURE: ImageBitmap = {
        let (width, height) = (108, 70);
        let pixels = (0..height)
            .flat_map(|y| (0..width).map(move |x| (x, y)))
            .flat_map(|(x, y)| {
                if (y / 6) % 3 == 1 && (x / 9) % 4 != 3 {
                    [60, 52, 48, 255]
                } else {
                    [242, 237, 230, 255]
                }
            })
            .collect();
        ImageBitmap::from_rgba8(width, height, pixels).expect("a picture of the cut")
    };
}

// The lazy list of `Scene::LazyLabel`, its padding, its rows' height and the
// space between them.
const LAZY_LIST: [f32; 4] = [40.0, 140.0, 200.0, 100.0];
const LAZY_PADDING: f32 = 8.0;
const LAZY_ROW: f32 = 20.0;
const LAZY_GAP: f32 = 6.0;

// The label of the lazy list's middle row, the one that changes.
const LAZY_LABEL: [f32; 4] = [
    LAZY_LIST[0] + LAZY_PADDING,
    LAZY_LIST[1] + LAZY_PADDING + LAZY_ROW + LAZY_GAP,
    LAZY_LIST[2] - 2.0 * LAZY_PADDING,
    LAZY_ROW,
];

/// A caret near the bottom, far from the spinner.
const CARET: [f32; 4] = [40.0, 372.0, 2.0, 16.0];

// The line at the top of `Scene::WallCursor`, the row its cursor rests on
// and the places of that row, one a step.
const CLOCK: [f32; 4] = [10.0, 10.0, 100.0, 12.0];
const CURSOR_ROW: [f32; 4] = [10.0, 300.0, 300.0, 12.0];
const CURSOR_PLACES: u32 = 10;

// Small spots scattered over the window, no two in a row or a column.
const SPOTS: [[f32; 4]; 10] = [
    [10.0, 14.0, 12.0, 12.0],
    [150.0, 40.0, 12.0, 12.0],
    [290.0, 70.0, 12.0, 12.0],
    [60.0, 120.0, 12.0, 12.0],
    [230.0, 150.0, 12.0, 12.0],
    [20.0, 230.0, 12.0, 12.0],
    [170.0, 262.0, 12.0, 12.0],
    [280.0, 300.0, 12.0, 12.0],
    [92.0, 344.0, 12.0, 12.0],
    [204.0, 380.0, 12.0, 12.0],
];

// The spots of `Scene::ManySpots`, 20 by 20 points each, 36 of them on
// the dark squares of a checkerboard of 34 points, 9 columns by 8 rows: two
// spots in a row or a column lie 68 points apart, two on a diagonal 34 by
// 34. The first three of the top row lie 67 points apart instead, the
// fourth 70 points past them.
fn many_spots() -> impl Iterator<Item = [f32; 4]> {
    let top = [4.0, 71.0, 138.0, 208.0, 276.0].map(|x| [x, 4.0, 20.0, 20.0]);
    let checkerboard = (1..8u8).flat_map(|row| {
        (0..9u8)
            .filter(move |column| (row + column) % 2 == 0)
            .map(move |column| {
                [
                    4.0 + 34.0 * f32::from(column),
                    4.0 + 34.0 * f32::from(row),
                    20.0,
                    20.0,
                ]
            })
    });
    top.into_iter().chain(checkerboard)
}

// The frames a target draws whole before one can draw a part: the first,
// with nothing to draw over.
const START_FRAMES: u32 = 1;

// The most frames a swapchain draws whole before one draws a part: one into
// each of its images, which first hold no frame, for a page that costs less
// drawn whole than copied. A heavier page draws the first frame whole and
// copies it into the images that follow.
const SWAPCHAIN_START_FRAMES: u32 = SWAPCHAIN_IMAGES as u32;

// The frames that change a small part of the window, after the renderer let
// its copy go, before it keeps a copy of the frame for images that come
// cleared again: the first, which it copies.
const COPY_AFTER: u32 = 1;

// The frames images that come cleared take whole before one takes a part:
// the first, and the one after it, which the renderer copies.
const CLEARED_START_FRAMES: u32 = START_FRAMES + COPY_AFTER;

// The steps `Scene::MovedThenStill` moves the page: enough frames in a row
// that change most of the window for the back-off to skip 64 frames, on a
// swapchain too, whose first frames take no summary.
const MOVES: u32 = 40;

/// The step at which the pane of [`Scene::GlassOnce`] shows: after a
/// swapchain frame drew a part of the window.
const GLASS_STEP: u32 = SWAPCHAIN_START_FRAMES + 1;

fn spot() -> Modifier {
    rect_modifier(SPOT)
}

fn shade(step: u32) -> Color {
    Color(0.2 + 0.12 * (step % 6) as f32, 0.75, 0.3, 1.0)
}

fn arc(scope: &mut dyn DrawScope, start: f32) {
    let size = scope.size();
    scope.draw_arc(
        Brush::solid(Color(0.3, 0.8, 1.0, 1.0)),
        Point::new(size.width * 0.5, size.height * 0.5),
        9.0,
        start,
        270.0,
        Stroke::new(3.0),
    );
}

fn star(center: Point, outer: f32) -> Path {
    let mut star = Path::new();
    for point in 0..10 {
        let angle = point as f32 * std::f32::consts::PI / 5.0;
        let radius = if point % 2 == 0 { outer } else { outer * 0.4 };
        let at = Point::new(
            center.x + radius * angle.cos(),
            center.y + radius * angle.sin(),
        );
        if point == 0 {
            star.move_to(at);
        } else {
            star.line_to(at);
        }
    }
    star.close();
    star
}

fn label_style(size: f32) -> TextStyle {
    TextStyle::from_span_style(SpanStyle {
        color: Some(Color::WHITE),
        font_size: TextUnit::Sp(size),
        ..Default::default()
    })
}

thread_local! {
    static PICTURES: [ImageBitmap; 2] = [[230, 80, 40, 255], [40, 90, 230, 255]]
        .map(|rgba| ImageBitmap::from_rgba8(2, 2, rgba.repeat(4)).expect("a solid image"));
}

/// A card of the still page: a gradient round rect under a border, a star
/// path, a row of dots and a label.
#[composable]
fn Card(index: usize) {
    let hue = (index % 7) as f32 / 7.0;
    Box(
        Modifier::empty()
            .size_points(60.0, 52.0)
            .padding(2.0)
            .rounded_corners(8.0)
            .border(
                1.0,
                Color(1.0, 1.0, 1.0, 0.35),
                RoundedCornerShape::uniform(8.0),
            )
            .draw_behind(move |scope| {
                let size = scope.size();
                scope.draw_round_rect(
                    Brush::linear_gradient(vec![
                        Color(0.2 + hue * 0.6, 0.3, 0.8 - hue * 0.5, 1.0),
                        Color(0.1, 0.5 + hue * 0.3, 0.4, 1.0),
                    ]),
                    CornerRadii::uniform(8.0),
                );
                let center = Point::new(size.width * 0.5, size.height * 0.5);
                scope.draw_path(
                    &star(center, 12.0),
                    Brush::solid(Color(1.0, 0.9, 0.4, 0.8)),
                    DrawStyle::Fill,
                );
                for dot in 0..6 {
                    scope.draw_circle(
                        Brush::solid(Color(1.0, 1.0, 1.0, 0.5)),
                        Point::new(6.0 + dot as f32 * 7.0, size.height - 6.0),
                        2.0,
                    );
                }
            }),
        BoxSpec::default(),
        move || {
            Text(
                format!("#{index}"),
                Modifier::empty().padding(3.0),
                label_style(9.0),
            );
        },
    );
}

#[composable]
fn Cards(scene: Scene, step: MutableState<u32>) {
    let shift = match scene {
        Scene::MovedPage => step.get() as f32,
        Scene::MovedThenStill => step.get().min(MOVES) as f32,
        _ => 0.0,
    };
    Column(
        Modifier::empty().offset(4.0, 4.0 - shift),
        ColumnSpec::default(),
        || {
            for row in 0..7 {
                Row(Modifier::empty(), RowSpec::default(), move || {
                    for column in 0..5 {
                        Card(row * 5 + column);
                    }
                });
            }
        },
    );
}

fn blur_pane(rect: [f32; 4]) -> Modifier {
    rect_modifier(rect)
        .backdrop_effect(RenderEffect::blur(6.0))
        .background(Color(1.0, 1.0, 1.0, 0.15))
        .rounded_corners(16.0)
}

/// An arc in `rect` drawn again `degrees` further a step.
fn arc_drawn_again(rect: [f32; 4], step: MutableState<u32>, degrees: f32) -> Modifier {
    rect_modifier(rect).draw_behind(move |scope| arc(scope, step.get() as f32 * degrees))
}

/// An arc in `rect` whose layer turns `degrees` a step.
fn arc_turned(rect: [f32; 4], step: MutableState<u32>, degrees: f32) -> Modifier {
    rect_modifier(rect)
        .graphics_layer(move || GraphicsLayer {
            rotation_z: step.get() as f32 * degrees,
            ..Default::default()
        })
        .draw_behind(|scope| arc(scope, 0.0))
}

/// A white box at the spot whose blurred shadow moves down a pixel a step.
fn shadowed(step: MutableState<u32>) -> Modifier {
    spot()
        .drop_shadow(
            LayerShape::Rounded(RoundedCornerShape::uniform(6.0)),
            move |shadow| {
                shadow.radius = 8.0;
                shadow.offset.y = (step.get() % 3) as f32;
                shadow.color = Color(0.0, 0.0, 0.0, 0.7);
            },
        )
        .background(Color::WHITE)
        .rounded_corners(6.0)
}

// A shader that paints its whole rect, red by the step: it writes over
// transparent content.
fn painted(step: u32) -> RenderEffect {
    let mut shader = RuntimeShader::new(&format!(
        "{RUNTIME_SHADER_PRELUDE_WGSL}
         @fragment fn effect_fs(input: VertexOutput) -> @location(0) vec4<f32> {{
             return vec4<f32>(u[0].x, input.uv.y, 0.4, 1.0);
         }}"
    ));
    shader.set_float(0, (step % 4) as f32 * 0.25);
    RenderEffect::runtime_shader(shader)
}

fn gradient(scope: &mut dyn DrawScope, step: u32) {
    scope.draw_round_rect(
        Brush::linear_gradient(vec![shade(step), Color(0.1, 0.2, 0.6, 1.0)]),
        CornerRadii::uniform(6.0),
    );
}

fn shrunk_clip(scope: &mut dyn DrawScope, step: u32) {
    let whole = Rect::from_size(scope.size());
    let shown = Rect::from_size(Size::new(whole.width - step as f32 * 3.0, whole.height));
    scope.clip_rect(shown, &mut |scope| {
        scope.draw_rect_at(whole, Brush::solid(shade(0)));
    });
}

fn growing_star(scope: &mut dyn DrawScope, step: u32) {
    scope.draw_path(
        &star(Point::new(12.0, 12.0), 8.0 + (step % 3) as f32),
        Brush::solid(Color(1.0, 0.4, 0.4, 1.0)),
        DrawStyle::Fill,
    );
}

// Rows of a hundred dots of 2 by 2 points, 3 points apart.
fn dot_rows(scope: &mut dyn DrawScope, rows: u32) {
    for index in 0..rows * 100 {
        let (row, column) = (index / 100, index % 100);
        scope.draw_rect_at(
            Rect {
                x: 8.0 + column as f32 * 3.0,
                y: 8.0 + row as f32 * 3.0,
                width: 2.0,
                height: 2.0,
            },
            Brush::solid(shade(index % 5)),
        );
    }
}

/// The modifier of the box `scene` changes at a step; `None` for a scene
/// that changes no box.
fn changing_box(scene: Scene, step: MutableState<u32>) -> Option<Modifier> {
    Some(match scene {
        Scene::Shape
        | Scene::UnderBlur
        | Scene::UnderBlurUnderBlur
        | Scene::UnderLiquidGlass
        | Scene::GlassOnce
        | Scene::MovedThenStill
        | Scene::SparseGrid
        | Scene::DotRows(_) => spot().background(shade(step.get())),
        Scene::Arc => arc_drawn_again(SPOT, step, 30.0),
        Scene::Gradient => spot().draw_behind(move |scope| gradient(scope, step.get())),
        Scene::ShrunkClip => spot().draw_behind(move |scope| shrunk_clip(scope, step.get())),
        Scene::Star => spot().draw_behind(move |scope| growing_star(scope, step.get())),
        Scene::TurnedLayer => arc_turned(SPOT, step, 15.0),
        Scene::FadedLayer => spot().graphics_layer(|| GraphicsLayer {
            alpha: 0.6,
            ..Default::default()
        }),
        Scene::BlurredContent => spot().blur(Dp(3.0)),
        Scene::Shadow => shadowed(step),
        Scene::Appearing if step.get() % 2 == 1 => spot().background(Color(0.9, 0.2, 0.2, 1.0)),
        Scene::PaintedLayer
        | Scene::ReplacingLayer
        | Scene::LateShader
        | Scene::EarlyShader
        | Scene::FadingGridUnderShader
        | Scene::SlowShader => {
            return empty_layer(scene, step);
        }
        Scene::Spinner | Scene::BareSpinner => arc_drawn_again(SPINNER, step, 12.0),
        Scene::TurnedSpinner => arc_turned(SPINNER, step, 12.0),
        Scene::Label
        | Scene::Picture
        | Scene::Appearing
        | Scene::MovedPage
        | Scene::FadingGrid
        | Scene::MovedCaster
        | Scene::SpinnerAndCaret
        | Scene::TenSpots
        | Scene::ManySpots
        | Scene::TurnedSurface
        | Scene::ShrunkParent
        | Scene::LazyLabel
        | Scene::WallCursor
        | Scene::ThinRowPair
        | Scene::GrazingL
        | Scene::GrazingCornerL
        | Scene::SwappedSiblings
        | Scene::SlowShaderAndSpot
        | Scene::LayeredEarlyShader
        | Scene::NestedSiblings
        | Scene::FlatSiblings
        | Scene::StatusOverParagraph => return None,
    })
}

// The shader `name`, which no other test draws, painting its rect green,
// filled red while it compiles.
fn unseen_shader(name: &str) -> RenderEffect {
    let mut shader = RuntimeShader::new(&format!(
        "{RUNTIME_SHADER_PRELUDE_WGSL}
         // window damage {name} shader {}
         @fragment fn effect_fs(input: VertexOutput) -> @location(0) vec4<f32> {{
             return vec4<f32>(0.1, 0.8, input.uv.y, 1.0);
         }}",
        std::process::id()
    ));
    shader.set_placeholder(Some(ShaderPlaceholder {
        color: Color(1.0, 0.0, 0.0, 1.0),
        shape: None,
    }));
    RenderEffect::runtime_shader(shader)
}

// A shader no other test draws, painting its rect green, filled red while
// it compiles: a long chain of steps, so its compile outlasts a few frames.
// Its steps hold the process's id, so no driver cache holds it.
fn slow_shader() -> RenderEffect {
    let process = std::process::id();
    let steps: String = (0..SLOW_SHADER_STEPS)
        .map(|step| format!("v = fract(sin(v * {step}.{process} + input.uv.x) * 43758.5453);\n"))
        .collect();
    let mut shader = RuntimeShader::new(&format!(
        "{RUNTIME_SHADER_PRELUDE_WGSL}
         @fragment fn effect_fs(input: VertexOutput) -> @location(0) vec4<f32> {{
             var v = input.uv.y;
             {steps}
             return vec4<f32>(0.1, 0.8, v, 1.0);
         }}"
    ));
    shader.set_placeholder(Some(ShaderPlaceholder {
        color: Color(1.0, 0.0, 0.0, 1.0),
        shape: None,
    }));
    RenderEffect::runtime_shader(shader)
}

// Same shape as `slow_shader`, salted in the fragment body so its compiled
// pipeline never collides with `slow_shader` or another salted shader in the
// driver's cache.
fn slow_shader_salted(salt: u32) -> RenderEffect {
    let process = std::process::id();
    let steps: String = (0..SLOW_SHADER_STEPS)
        .map(|step| {
            format!("v = fract(sin(v * {step}.{process} + input.uv.x + {salt}.0) * 43758.5453);\n")
        })
        .collect();
    let mut shader = RuntimeShader::new(&format!(
        "{RUNTIME_SHADER_PRELUDE_WGSL}
         @fragment fn effect_fs(input: VertexOutput) -> @location(0) vec4<f32> {{
             var v = input.uv.y;
             {steps}
             return vec4<f32>(0.1, 0.8, v, 1.0);
         }}"
    ));
    shader.set_placeholder(Some(ShaderPlaceholder {
        color: Color(1.0, 0.0, 0.0, 1.0),
        shape: None,
    }));
    RenderEffect::runtime_shader(shader)
}

// The steps of the slow shader.
const SLOW_SHADER_STEPS: u32 = 2000;

#[composable]
fn Changing(scene: Scene, step: MutableState<u32>) {
    match scene {
        Scene::Label => {
            Text(
                format!("{}", step.get() * 7),
                rect_modifier([SPOT[0], SPOT[1], 60.0, 20.0]),
                label_style(14.0),
            );
        }
        Scene::SpinnerAndCaret => {
            Box(
                arc_drawn_again(SPINNER, step, 12.0),
                BoxSpec::default(),
                || {},
            );
            Box(
                rect_modifier(CARET).background(shade(step.get())),
                BoxSpec::default(),
                || {},
            );
        }
        Scene::TenSpots
        | Scene::ManySpots
        | Scene::ThinRowPair
        | Scene::GrazingL
        | Scene::GrazingCornerL
        | Scene::SwappedSiblings => Spots(scene, step),
        Scene::WallCursor => WallCursor(step),
        Scene::SlowShaderAndSpot | Scene::LayeredEarlyShader => ShaderScene(scene, step),
        Scene::MovedCaster => {
            let [x, y, width, height] = SPOT;
            Box(
                rect_modifier([x, y + step.get() as f32, width, height]),
                BoxSpec::default(),
                move || {
                    Box(
                        Modifier::empty()
                            .size_points(width, height)
                            .graphics_layer(|| GraphicsLayer {
                                shadow_elevation: 6.0,
                                ..Default::default()
                            })
                            .background(Color::WHITE),
                        BoxSpec::default(),
                        || {},
                    );
                },
            );
        }
        Scene::TurnedSurface
        | Scene::ShrunkParent
        | Scene::LazyLabel
        | Scene::StatusOverParagraph
        | Scene::NestedSiblings
        | Scene::FlatSiblings => TreeScene(scene, step),
        Scene::Picture => {
            let picture = PICTURES.with(|pictures| pictures[(step.get() % 2) as usize].clone());
            Image(
                picture,
                None,
                spot(),
                Alignment::CENTER,
                ContentScale::FillBounds,
                1.0,
                None,
            );
        }
        _ => {
            let shaded = matches!(scene, Scene::FadedLayer | Scene::BlurredContent);
            if let Some(modifier) = changing_box(scene, step) {
                Box(modifier, BoxSpec::default(), move || {
                    if shaded {
                        Box(
                            Modifier::empty()
                                .size_points(SPOT[2], SPOT[3])
                                .background(shade(step.get())),
                            BoxSpec::default(),
                            || {},
                        );
                    }
                });
            }
        }
    }
}

// Where `Scene::NestedSiblings` draws its layers, below the glass.
const SIBLINGS: [f32; 4] = [96.0, 210.0, 76.0, 24.0];
// The alpha of the two layers that hold each fill of the siblings, outer
// then inner.
const SIBLING_ALPHAS: [f32; 2] = [0.8, 0.9];

// The fill of the `child` of the `sibling` at `step`.
fn sibling_fill(sibling: usize, child: usize, step: u32) -> Color {
    match (sibling, child) {
        (0, 0) => Color(0.9, 0.1, 0.1, 1.0),
        (0, _) => shade(step),
        (_, 0) => Color(0.1, 0.2, 0.9, 1.0),
        _ => Color(0.9, 0.8, 0.1, 1.0),
    }
}

// `modifier` under a layer of `alpha`, or as it is without one.
fn translucent(modifier: Modifier, alpha: Option<f32>) -> Modifier {
    match alpha {
        Some(alpha) => modifier.graphics_layer(move || GraphicsLayer {
            alpha,
            ..Default::default()
        }),
        None => modifier,
    }
}

// The fills of `Scene::NestedSiblings`: in two translucent layers side by
// side, each holding two translucent layers, each of those holding a fill,
// which keeps it a layer, when `nested`; else flat at the alpha of both. A
// first child's fill covers the top half of its layer, a second child's the
// bottom half: a fill drawn in another child's layer shows in its empty
// half. The blur pane over the glass shows at odd steps.
#[composable]
fn Siblings(nested: bool, step: MutableState<u32>) {
    let [x, y, _, height] = SIBLINGS;
    let [outer, inner] = SIBLING_ALPHAS.map(|alpha| nested.then_some(alpha));
    for sibling in 0..2 {
        let left = x + sibling as f32 * 40.0;
        Box(
            translucent(rect_modifier([left, y, 36.0, height]), outer),
            BoxSpec::default(),
            move || {
                for child in 0..2 {
                    let fill = sibling_fill(sibling, child, step.get());
                    let fill = if nested {
                        fill
                    } else {
                        Color(
                            fill.0,
                            fill.1,
                            fill.2,
                            SIBLING_ALPHAS[0] * SIBLING_ALPHAS[1],
                        )
                    };
                    Box(
                        translucent(
                            rect_modifier([child as f32 * 18.0, 0.0, 16.0, height]),
                            inner,
                        ),
                        BoxSpec::default(),
                        move || {
                            let half = height / 2.0;
                            Box(
                                rect_modifier([0.0, child as f32 * half, 16.0, half])
                                    .background(fill),
                                BoxSpec::default(),
                                || {},
                            );
                        },
                    );
                }
            },
        );
    }
    if step.get() % 2 == 1 {
        Box(blur_pane(GLASS), BoxSpec::default(), || {});
    }
}

// Step stride used by `SlowShaderAndSpot` to encode a shader batch index in the
// upper part of `step` and the frame counter in the lower part.
const SLOW_SHADER_BATCH_STRIDE: u32 = 1000;

// The scenes with a layer painted by a shader no other test draws.
#[composable]
fn ShaderScene(scene: Scene, step: MutableState<u32>) {
    if matches!(scene, Scene::SlowShaderAndSpot) {
        SlowShaderAndSpot(step);
        return;
    }
    for layer in 0..3 {
        Box(
            rect_modifier([0.0, 0.0, WIDTH as f32, HEIGHT as f32]).background(shade(layer)),
            BoxSpec::default(),
            || {},
        );
    }
    Box(
        spot().graphics_layer(|| GraphicsLayer {
            render_effect: Some(unseen_shader("layered early")),
            ..Default::default()
        }),
        BoxSpec::default(),
        || {},
    );
}

// Keep both boxes in the tree from step 0 and attach the slow shaders once
// the 3-image swapchain is in partial-repaint mode so every image holds
// `Damage::Part` stand-ins across partial frames. Bumping the encoded batch
// attaches a fresh salted shader pair if an earlier batch finishes compiling
// under parallel CI load on a fast driver.
#[composable]
fn SlowShaderAndSpot(step: MutableState<u32>) {
    let batches = remember(|| RefCell::new(Vec::<(RenderEffect, RenderEffect)>::new()));
    let value = step.get();
    let batch = (value / SLOW_SHADER_BATCH_STRIDE) as usize;
    let frame = value % SLOW_SHADER_BATCH_STRIDE;
    let active = batch > 0 || frame >= 5;
    let pair = active.then(|| {
        batches.with(|cell| {
            let mut list = cell.borrow_mut();
            while list.len() <= batch {
                let id = u32::try_from(list.len()).expect("batch index fits u32");
                list.push((
                    slow_shader_salted(id * 2 + 1),
                    slow_shader_salted(id * 2 + 2),
                ));
            }
            list[batch].clone()
        })
    });
    let (shader_a, shader_b) = pair.map_or((None, None), |(a, b)| (Some(a), Some(b)));
    Box(
        spot().graphics_layer(move || GraphicsLayer {
            render_effect: shader_a.clone(),
            ..Default::default()
        }),
        BoxSpec::default(),
        || {},
    );
    Box(
        rect_modifier([60.0, 20.0, 24.0, 24.0]).graphics_layer(move || GraphicsLayer {
            render_effect: shader_b.clone(),
            ..Default::default()
        }),
        BoxSpec::default(),
        || {},
    );
    Box(
        rect_modifier(SPINNER).background(shade(frame)),
        BoxSpec::default(),
        || {},
    );
}

// The line of `Scene::WallCursor`, new each step, and its cursor, on
// another place of its row each step.
#[composable]
fn WallCursor(step: MutableState<u32>) {
    Box(
        rect_modifier(CLOCK).background(shade(step.get())),
        BoxSpec::default(),
        || {},
    );
    let place = (step.get() % CURSOR_PLACES) as f32;
    let [x, y, _, height] = CURSOR_ROW;
    Box(
        rect_modifier([x + place * 30.0, y, height, height]).background(Color::WHITE),
        BoxSpec::default(),
        || {},
    );
}

// The spots of `Scene::TenSpots`, `Scene::ManySpots`, or `Scene::ThinRowPair`,
// changing colour a step.
#[composable]
fn Spots(scene: Scene, step: MutableState<u32>) {
    if scene == Scene::SwappedSiblings {
        SwappedSiblings(step);
        return;
    }
    let spots: Vec<[f32; 4]> = match scene {
        Scene::ManySpots => many_spots().collect(),
        Scene::ThinRowPair => vec![[20.0, 120.0, 3.0, 3.0], [168.0, 120.0, 3.0, 3.0]],
        Scene::GrazingL => vec![[20.0, 40.0, 80.0, 200.0], [100.0, 160.0, 80.0, 80.0]],
        Scene::GrazingCornerL => vec![[20.0, 160.0, 80.0, 80.0], [100.0, 40.0, 80.0, 199.0]],
        _ => SPOTS.to_vec(),
    };
    for spot in spots {
        Box(
            rect_modifier(spot).background(shade(step.get())),
            BoxSpec::default(),
            || {},
        );
    }
}

// The box of a layer with nothing to draw: one a shader paints, its colour
// read in the layer's block as a control's stage reads its animation; one a
// shader no other test draws paints from step 1 on, and one another paints
// from the start; and one that replaces what lies beneath it every other
// step.
fn empty_layer(scene: Scene, step: MutableState<u32>) -> Option<Modifier> {
    match scene {
        Scene::PaintedLayer => Some(spot().graphics_layer(move || GraphicsLayer {
            render_effect: Some(painted(step.get())),
            ..Default::default()
        })),
        Scene::LateShader if step.get() >= 1 => Some(spot().graphics_layer(|| GraphicsLayer {
            render_effect: Some(unseen_shader("late")),
            ..Default::default()
        })),
        Scene::LateShader => None,
        Scene::EarlyShader => Some(spot().graphics_layer(|| GraphicsLayer {
            render_effect: Some(unseen_shader("early")),
            ..Default::default()
        })),
        Scene::FadingGridUnderShader if step.get() >= 1 => {
            Some(spot().graphics_layer(|| GraphicsLayer {
                render_effect: Some(unseen_shader("grid")),
                ..Default::default()
            }))
        }
        Scene::FadingGridUnderShader => None,
        Scene::SlowShader => Some(spot().graphics_layer(|| GraphicsLayer {
            render_effect: Some(slow_shader()),
            ..Default::default()
        })),
        _ if step.get() % 2 == 1 => Some(spot().graphics_layer(|| GraphicsLayer {
            blend_mode: BlendMode::Src,
            ..Default::default()
        })),
        _ => None,
    }
}

#[composable]
fn ListLabel(text: String) {
    Text(text, Modifier::empty().height(LAZY_ROW), label_style(14.0));
}

#[composable]
fn LazyLabels(step: MutableState<u32>) {
    let state = rememberLazyListState();
    LazyColumn(
        rect_modifier(LAZY_LIST)
            .background(Color(0.15, 0.15, 0.2, 1.0))
            .rounded_corners(6.0)
            .padding(LAZY_PADDING),
        state,
        LazyColumnSpec::new().vertical_arrangement(LinearArrangement::SpacedBy(LAZY_GAP)),
        move |scope| {
            scope.item_keyed(Some(0), None, || {
                ListLabel("Static item: ready".to_owned());
            });
            scope.item_keyed(Some(1), None, move || {
                ListLabel(format!("Lazy Pulse: {}", step.get() * 7));
            });
            scope.item_keyed(Some(2), None, || {
                ListLabel("Static item: complete".to_owned());
            });
        },
    );
}

// The scenes that compose a tree of their own: a plane turning in a 3D
// scene, a box shrinking around its child, and a lazy list.
#[composable]
fn TreeScene(scene: Scene, step: MutableState<u32>) {
    match scene {
        Scene::ShrunkParent => ShrinkingParent(step),
        Scene::LazyLabel => LazyLabels(step),
        Scene::StatusOverParagraph => StatusOverParagraph(step),
        Scene::NestedSiblings | Scene::FlatSiblings => {
            Siblings(scene == Scene::NestedSiblings, step);
        }
        _ => TurningSurface(step),
    }
}

#[composable]
fn StatusOverParagraph(step: MutableState<u32>) {
    let ink = TextStyle::from_span_style(SpanStyle {
        color: Some(Color(0.2, 0.18, 0.16, 1.0)),
        font_size: TextUnit::Sp(36.0),
        ..Default::default()
    });
    Box(rect_modifier(CUT), BoxSpec::default(), move || {
        Canvas(Modifier::empty().fill_max_size(), |scope| {
            scope.draw_image(CUT_PICTURE.with(Clone::clone));
            scope.draw_rect_stroked(Brush::solid(Color(0.5, 0.6, 0.9, 1.0)), Stroke::new(1.0));
        });
        let [x, y, paragraph_width, paragraph_height] = PARAGRAPH;
        let ink = ink.clone();
        Box(
            Modifier::empty()
                .offset(x, y)
                .size(Size::new(paragraph_width, paragraph_height))
                .background(Color(0.95, 0.93, 0.9, 1.0)),
            BoxSpec::default(),
            move || {
                BasicText(
                    "The yellow tram climbs the narrow streets of Graca, Mouraria and Alfama. With a day ticket you can get off anywhere and come back later.",
                    Modifier::empty().fill_max_size(),
                    ink.clone(),
                    TextOverflow::ScaleDown {
                        min_font_size_sp: 6.0,
                    },
                    true,
                    usize::MAX,
                    1,
                );
            },
        );
        Row(
            Modifier::empty().align(Alignment::TOP_END).padding(8.0),
            RowSpec::default(),
            || {
                for _ in 0..5 {
                    GlassSurface(
                        Modifier::empty().size(Size::new(14.0, 14.0)),
                        Glass::frosted().shape(LiquidShape::Capsule),
                        || {},
                    );
                }
            },
        );
        if step.get() == STATUS_STEP {
            GlassSurface(
                Modifier::empty()
                    .align(Alignment::BOTTOM_START)
                    .padding(8.0),
                Glass::frosted().shape(LiquidShape::Capsule),
                || {
                    Text(
                        "Copied",
                        Modifier::empty().padding_symmetric(12.0, 6.0),
                        label_style(13.0),
                    );
                },
            );
        }
    });
}

// The scene of `Scene::ShrunkParent`: a box that clips a child of the spot's
// size and loses three points of width a step.
#[composable]
fn ShrinkingParent(step: MutableState<u32>) {
    let [x, y, width, height] = SPOT;
    let shrunk = Size::new(width - step.get() as f32 * 3.0, height);
    Box(
        Modifier::empty().offset(x, y).size(shrunk).clip_to_bounds(),
        BoxSpec::default(),
        move || {
            Box(
                Modifier::empty()
                    .required_size(Size::new(width, height))
                    .background(shade(0)),
                BoxSpec::default(),
                || {},
            );
        },
    );
}

// The scene of `Scene::TurnedSurface`: a plane seen from 300 points away,
// turned a fifth of a radian about the vertical a step.
#[composable]
fn TurningSurface(step: MutableState<u32>) {
    let plane = remember(|| Arc::new(Mesh::plane())).with(Arc::clone);
    Box(
        rect_modifier(TURNING_SCENE)
            .background(Color(0.1, 0.1, 0.16, 1.0))
            .scene3d(|| {
                Scene3d::new(Camera::look_at(
                    Vec3::new(0.0, 0.0, -300.0),
                    Vec3::ZERO,
                    Vec3::new(0.0, 1.0, 0.0),
                    300.0,
                ))
            }),
        BoxSpec::default(),
        move || {
            let plane = Arc::clone(&plane);
            Box(
                Modifier::empty()
                    .required_size(Size {
                        width: 64.0,
                        height: 64.0,
                    })
                    .mesh_surface(move || MeshSurface {
                        mesh: Arc::clone(&plane),
                        transform: Mat4::translation(Vec3::new(-0.5, -0.5, 0.0))
                            .then(&Mat4::scaling(Vec3::new(80.0, 80.0, 1.0)))
                            .then(&Mat4::rotation_y(step.get() as f32 * 0.2)),
                        material: Material::Unlit,
                        casts_shadow: false,
                        solid: true,
                    })
                    .background(Color(0.9, 0.6, 0.1, 1.0)),
                BoxSpec::default(),
                || {},
            );
        },
    );
}

#[composable]
fn SparseTiles() {
    // 16 by 16 tiles of 4 by 4 points spaced 10 points apart: 256 draw items
    // whose total pixel area with the background stays around 1.03 windows,
    // well below the two-window coverage threshold.
    for row in 0..16u32 {
        for col in 0..16u32 {
            let x = 8.0 + col as f32 * 10.0;
            let y = 8.0 + row as f32 * 10.0;
            let tint = Color(
                0.2 + (col as f32) * 0.04,
                0.2 + (row as f32) * 0.04,
                0.55,
                1.0,
            );
            Box(
                rect_modifier([x, y, 4.0, 4.0]).background(tint),
                BoxSpec::default(),
                || {},
            );
        }
    }
}

// What `scene` shows under the part of the page that changes.
#[composable]
fn Resting(scene: Scene, step: MutableState<u32>) {
    match scene {
        Scene::SparseGrid | Scene::FadingGrid | Scene::FadingGridUnderShader => SparseTiles(),
        Scene::DotRows(rows) => {
            let dots = Modifier::empty()
                .fill_max_size()
                .draw_behind(move |scope| dot_rows(scope, rows));
            Box(dots, BoxSpec::default(), || {});
        }
        Scene::BareSpinner => {}
        _ => Cards(scene, step),
    }
}

#[composable]
fn Page(scene: Scene, step: MutableState<u32>) {
    let ground = if matches!(scene, Scene::FadingGrid | Scene::FadingGridUnderShader) {
        shade(step.get())
    } else {
        Color(0.06, 0.06, 0.1, 1.0)
    };
    Box(
        Modifier::empty().fill_max_size().background(ground),
        BoxSpec::default(),
        move || {
            Resting(scene, step);
            Changing(scene, step);
            match scene {
                Scene::UnderBlur => {
                    Box(blur_pane(GLASS), BoxSpec::default(), || {});
                }
                Scene::GlassOnce if step.get() == GLASS_STEP => {
                    Box(blur_pane(GLASS), BoxSpec::default(), || {});
                }
                Scene::UnderBlurUnderBlur => {
                    Box(blur_pane(GLASS), BoxSpec::default(), || {});
                    Box(blur_pane(UPPER_GLASS), BoxSpec::default(), || {});
                }
                Scene::UnderLiquidGlass => {
                    GlassSurface(rect_modifier(GLASS), Glass::frosted(), || {});
                }
                Scene::Spinner | Scene::TurnedSpinner | Scene::SpinnerAndCaret => {
                    GlassSurface(rect_modifier(GLASS), Glass::frosted(), || {});
                    GlassSurface(rect_modifier(UPPER_GLASS), Glass::frosted(), || {});
                }
                _ => {}
            }
        },
    );
}

/// An image the renderer can draw and copy from, but not copy into: frames
/// compose in the renderer's own target, which keeps the frame before.
const COMPOSED: wgpu::TextureUsages =
    wgpu::TextureUsages::RENDER_ATTACHMENT.union(wgpu::TextureUsages::COPY_SRC);
/// An image the renderer draws straight into unless the frame reads the page
/// through glass.
const UNSAMPLED: wgpu::TextureUsages = COMPOSED.union(wgpu::TextureUsages::COPY_DST);
/// An image every frame draws straight into, whole.
const DIRECT: wgpu::TextureUsages = UNSAMPLED.union(wgpu::TextureUsages::TEXTURE_BINDING);
/// The images of a swapchain.
const SWAPCHAIN_IMAGES: usize = 3;

fn image_number(index: usize) -> u32 {
    u32::try_from(index).expect("a swapchain holds few images")
}

/// What a frame draws over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Keeper {
    /// The renderer's own composition target, which keeps the frame before.
    Composition,
    /// The images of a swapchain of these usages in turn, each holding the
    /// frame drawn into it last, as a surface that keeps presented images
    /// hands them out.
    Swapchain(wgpu::TextureUsages),
    // The images of a swapchain in turn, where every other frame gets one
    // that held nothing, into which the surface copied the picture that it
    // presented last.
    Copied,
    /// An image that comes cleared, as a WebGPU canvas hands them out: the
    /// renderer keeps the frame in its own target and copies it in.
    Cleared,
    // The one texture that a caller draws every frame into.
    Texture,
}

const KEEPERS: [Keeper; 5] = [
    Keeper::Composition,
    Keeper::Swapchain(DIRECT),
    Keeper::Copied,
    Keeper::Cleared,
    Keeper::Texture,
];

impl Keeper {
    /// The frames drawn whole before one draws a part.
    fn start_frames(self) -> u32 {
        match self {
            Self::Composition | Self::Copied | Self::Texture => START_FRAMES,
            Self::Swapchain(_) => SWAPCHAIN_START_FRAMES,
            Self::Cleared => CLEARED_START_FRAMES,
        }
    }
}

/// How a frame is drawn into an image.
#[derive(Clone, Copy)]
enum Draw {
    /// Into a texture the caller hands in.
    Untracked,
    /// Into the swapchain image of this index, holding the frame drawn
    /// into it last when the flag says so.
    Swapchain(u32, bool),
    // Into the swapchain image of the first index, which holds the picture of
    // the image of the second.
    Copied(u32, Option<u32>),
    /// Into an image that comes cleared.
    Cleared,
    // Into the texture that takes every frame.
    Kept,
}

/// The colour an image that comes cleared holds before a frame draws into
/// it: a frame that leaves a pixel undrawn shows it.
const CLEARED_TO: wgpu::Color = wgpu::Color {
    r: 1.0,
    g: 0.0,
    b: 1.0,
    a: 1.0,
};

/// A presentable image and its view.
struct Image {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
}

/// A page of a scene drawn as a window shows it, into presentable images.
struct Harness {
    shell: AppShell<WgpuRenderer>,
    step: Rc<RefCell<Option<MutableState<u32>>>>,
    keeper: Keeper,
    composed: Image,
    swapchain: [Image; SWAPCHAIN_IMAGES],
    /// The frames drawn into the swapchain.
    presented: usize,
    /// The frame, by its place among the frames drawn into the swapchain,
    /// whose image comes without the frame it held.
    unkept: Option<usize>,
    // The images the swapchain hands out first, by index, before it hands
    // them out in turn.
    order: &'static [usize],
    // By index, whether the swapchain handed the image out.
    handed_out: [bool; SWAPCHAIN_IMAGES],
    direct: Image,
}

/// A frame drawn over the frame its keeper holds, and whole.
struct Frame {
    /// The statistics of the frame drawn over the frame its keeper holds.
    stats: RenderStatsSnapshot,
    kept: Vec<u8>,
    direct: Vec<u8>,
}

impl Harness {
    /// The page of `scene` at `scale` device pixels per logical one.
    fn new(renderer: WgpuRenderer, scene: Scene, scale: f32, keeper: Keeper) -> Self {
        let device = renderer.try_device().expect("device").clone();
        let image = |usage| {
            let (texture, view) = support::render_target(
                &device,
                WIDTH,
                HEIGHT,
                wgpu::TextureFormat::Rgba8Unorm,
                usage,
            );
            Image { texture, view }
        };
        let swapchain_usage = match keeper {
            Keeper::Composition | Keeper::Copied | Keeper::Cleared | Keeper::Texture => DIRECT,
            Keeper::Swapchain(usage) => usage,
        };
        let swapchain = std::array::from_fn(|_| image(swapchain_usage));
        let (composed, direct) = (image(COMPOSED), image(DIRECT));
        let step: Rc<RefCell<Option<MutableState<u32>>>> = Rc::new(RefCell::new(None));
        let slot = Rc::clone(&step);
        let mut shell = AppShell::new(renderer, location_key(file!(), line!(), column!()), {
            move || {
                let state = cranpose_core::rememberMutableStateOf(|| 0u32);
                *slot.borrow_mut() = Some(state);
                Page(scene, state);
            }
        });
        shell.set_density(scale);
        shell.set_buffer_size(WIDTH, HEIGHT);
        shell.set_viewport(WIDTH as f32 / scale, HEIGHT as f32 / scale);
        shell.update();
        Self {
            shell,
            step,
            keeper,
            composed,
            swapchain,
            presented: 0,
            unkept: None,
            order: &[],
            handed_out: [false; SWAPCHAIN_IMAGES],
            direct,
        }
    }

    /// The frame of `step` drawn over the frame its keeper holds, and then
    /// into the direct image, whole.
    fn frame(&mut self, step: u32) -> Frame {
        self.update(step);
        self.draw()
    }

    // The page at `step`, updated but not drawn.
    fn update(&mut self, step: u32) {
        let state = self
            .step
            .borrow()
            .as_ref()
            .copied()
            .expect("the page remembers its step");
        self.shell.debug_enter_app_context(|| state.set(step));
        self.shell.update();
    }

    // The page drawn into the next image of a surface that copies pictures:
    // every other image comes without the picture it held.
    fn draw_copied(&mut self) -> (Vec<u8>, RenderStatsSnapshot) {
        let index = self.presented % SWAPCHAIN_IMAGES;
        let last = self
            .presented
            .checked_sub(1)
            .map(|last| last % SWAPCHAIN_IMAGES);
        let new = !self.handed_out[index] || self.presented % 2 == 1;
        self.handed_out[index] = true;
        self.presented += 1;
        let holds = if new { last } else { Some(index) };
        if let Some(from) = holds.filter(|from| *from != index) {
            let renderer = self.shell.renderer();
            let device = renderer.try_device().expect("device").clone();
            let queue = renderer.try_queue_for_tests().expect("queue").clone();
            copy(
                &device,
                &queue,
                (&self.swapchain[from], &self.swapchain[index]),
            );
        }
        let how = Draw::Copied(image_number(index), holds.map(image_number));
        draw(&mut self.shell, &self.swapchain[index], how)
    }

    // The page drawn over the frame its keeper holds, and then into the
    // direct image, whole.
    fn draw(&mut self) -> Frame {
        let (kept, stats) = match self.keeper {
            Keeper::Composition => draw(&mut self.shell, &self.composed, Draw::Untracked),
            Keeper::Swapchain(_) => {
                let index = self
                    .order
                    .get(self.presented)
                    .copied()
                    .unwrap_or(self.presented % SWAPCHAIN_IMAGES);
                let kept = self.handed_out[index] && self.unkept != Some(self.presented);
                self.handed_out[index] = true;
                self.presented += 1;
                let image = Draw::Swapchain(image_number(index), kept);
                draw(&mut self.shell, &self.swapchain[index], image)
            }
            Keeper::Copied => self.draw_copied(),
            Keeper::Cleared => draw(&mut self.shell, &self.swapchain[0], Draw::Cleared),
            Keeper::Texture => draw(&mut self.shell, &self.swapchain[0], Draw::Kept),
        };
        let (direct, direct_stats) = draw(&mut self.shell, &self.direct, Draw::Untracked);
        assert_eq!(
            direct_stats.damage,
            FrameDamage::Untracked,
            "a frame drawn straight into the image keeps no frame"
        );
        Frame {
            stats,
            kept,
            direct,
        }
    }
}

// Copies the pixels of `from` into `to`.
fn copy(device: &wgpu::Device, queue: &wgpu::Queue, (from, to): (&Image, &Image)) {
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("copied picture"),
    });
    encoder.copy_texture_to_texture(
        from.texture.as_image_copy(),
        to.texture.as_image_copy(),
        to.texture.size(),
    );
    queue.submit([encoder.finish()]);
}

/// Draws the shell's scene into `image` as `how` says: its pixels and the
/// frame's statistics.
fn draw(
    shell: &mut AppShell<WgpuRenderer>,
    image: &Image,
    how: Draw,
) -> (Vec<u8>, RenderStatsSnapshot) {
    let renderer = shell.renderer();
    let device = renderer.try_device().expect("device").clone();
    let queue = renderer.try_queue_for_tests().expect("queue").clone();
    match how {
        Draw::Untracked => {
            support::render_drawn(renderer, &image.texture, &image.view)
                .expect("the frame renders");
        }
        Draw::Swapchain(index, kept) => {
            support::draw_settled(renderer, |renderer| {
                renderer.render_swapchain_image_for_tests(
                    &image.texture,
                    &image.view,
                    index,
                    image_number(SWAPCHAIN_IMAGES),
                    kept,
                )
            })
            .expect("the frame renders");
        }
        Draw::Copied(index, holds) => {
            let number = wgpu::SurfaceImage {
                index,
                kept: holds == Some(index),
                copy_of: holds.filter(|holds| *holds != index),
                copies: true,
                images: image_number(SWAPCHAIN_IMAGES),
            };
            support::draw_settled(renderer, |renderer| {
                renderer.render_surface_image_for_tests(&image.texture, &image.view, Some(number))
            })
            .expect("the frame renders");
        }
        Draw::Cleared => {
            clear(&device, &queue, image);
            support::draw_settled(renderer, |renderer| {
                renderer.render_surface_image_for_tests(&image.texture, &image.view, None)
            })
            .expect("the frame renders");
        }
        Draw::Kept => {
            support::draw_settled(renderer, |renderer| {
                renderer.render_kept_texture(&image.view)
            })
            .expect("the frame renders");
        }
    }
    assert_eq!(renderer.device_error_count_for_tests(), 0);
    let stats = renderer.last_frame_stats().expect("frame statistics");
    (
        support::read_texture(&device, &queue, &image.texture),
        stats,
    )
}

/// Fills `image` with [`CLEARED_TO`], as a surface hands out an image that
/// holds none of the frames before.
fn clear(device: &wgpu::Device, queue: &wgpu::Queue, image: &Image) {
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("cleared image"),
    });
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("cleared image"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: &image.view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(CLEARED_TO),
                store: wgpu::StoreOp::Store,
            },
        })],
        ..Default::default()
    });
    queue.submit([encoder.finish()]);
}

fn holds(damage: FrameDamage, x: usize, y: usize) -> bool {
    match damage {
        FrameDamage::Untracked => false,
        FrameDamage::Skipped | FrameDamage::Full => true,
        FrameDamage::Part(rects) => rects.contains(x as u32, y as u32),
    }
}

/// Whether the frame changed nothing, and drew nothing for it.
fn no_damage(damage: FrameDamage) -> bool {
    matches!(damage, FrameDamage::Part(rects) if rects.rects().is_empty())
}

/// Asserts every pixel that differs between `before` and `after` lies
/// within `damage`.
fn assert_covers(label: &str, damage: FrameDamage, before: &[u8], after: &[u8]) {
    let outside: Vec<_> = support::differing_pixels(WIDTH, before, after)
        .into_iter()
        .filter(|&(x, y, _, _)| !holds(damage, x, y))
        .collect();
    assert!(
        outside.is_empty(),
        "{label}: {} changed pixels lie outside the damage {damage:?}: {}",
        outside.len(),
        support::describe_differing(&outside)
    );
}

fn around(rect: [f32; 4], margin: f32) -> [f32; 4] {
    [
        rect[0] - margin,
        rect[1] - margin,
        rect[2] + margin * 2.0,
        rect[3] + margin * 2.0,
    ]
}

impl Scene {
    /// The window pixels a step may change: the spot, what draws from it,
    /// and the panes over it.
    fn reach(self) -> [f32; 4] {
        match self {
            Self::UnderBlur | Self::UnderLiquidGlass => around(GLASS, 32.0),
            Self::NestedSiblings | Self::FlatSiblings => {
                let bottom = SIBLINGS[1] + SIBLINGS[3];
                around([GLASS[0], GLASS[1], GLASS[2], bottom - GLASS[1]], 32.0)
            }
            Self::UnderBlurUnderBlur => {
                let right = (UPPER_GLASS[0] + UPPER_GLASS[2]).max(GLASS[0] + GLASS[2]);
                let bottom = (UPPER_GLASS[1] + UPPER_GLASS[3]).max(GLASS[1] + GLASS[3]);
                around(
                    [GLASS[0], GLASS[1], right - GLASS[0], bottom - GLASS[1]],
                    32.0,
                )
            }
            Self::Label => around([SPOT[0], SPOT[1], 60.0, 20.0], 8.0),
            Self::Shadow | Self::BlurredContent => around(SPOT, 32.0),
            // A turned square reaches past its box by a fifth of its side.
            Self::TurnedLayer => around(SPOT, 12.0),
            Self::Spinner | Self::TurnedSpinner => around(SPINNER, 12.0),
            Self::TurnedSurface => around(TURNING_SCENE, 8.0),
            // Less than the gap to the rows above and below.
            Self::LazyLabel => around(LAZY_LABEL, LAZY_GAP / 2.0),
            Self::StatusOverParagraph => around(CUT, 48.0),
            _ => around(SPOT, 8.0),
        }
    }
}

/// Asserts `damage` is rects within `reach`.
fn assert_within(label: &str, damage: FrameDamage, reach: [f32; 4]) {
    let FrameDamage::Part(rects) = damage else {
        panic!("{label}: a small change must report rects, not {damage:?}");
    };
    let [left, top, reach_width, reach_height] = reach;
    for &[x, y, width, height] in rects.rects() {
        assert!(
            x as f32 >= left
                && y as f32 >= top
                && (x + width) as f32 <= left + reach_width
                && (y + height) as f32 <= top + reach_height,
            "{label}: the damage {damage:?} reaches past {reach:?}"
        );
    }
}

/// Renders `scene` for [`STEPS`] changes after a still frame and checks
/// each frame's damage against the pixels it changed.
fn assert_damage_holds_the_changes(scene: Scene) {
    for keeper in KEEPERS {
        for scale in SCALES {
            assert_damage_holds_the_changes_at(scene, scale, keeper);
        }
    }
}

/// A headless renderer whose display format is the composition format, so
/// an image of [`DIRECT`] usages takes frames straight, or `None` without a
/// GPU.
fn renderer() -> Option<(MutexGuard<'static, ()>, WgpuRenderer)> {
    match support::headless_renderer_parts_with_display_format(wgpu::TextureFormat::Rgba8Unorm) {
        Ok(parts) => Some(parts),
        Err(err) => {
            eprintln!("skipping (headless WGPU init failed): {err}");
            None
        }
    }
}

// A frame that draws a stand-in while a pipeline compiles keeps its frame in
// its swapchain image, the part it drew marked: once the pipeline lands,
// each image draws only what changed since its frame and that part, never
// the whole window, and every frame equals the frame drawn whole.
#[test]
fn a_frame_drawn_with_a_stand_in_keeps_its_image_with_the_stand_in_marked() {
    let Some((_lock, renderer)) = support::headless_renderer_parts_compiling_in_background_for(
        wgpu::TextureFormat::Rgba8Unorm,
    )
    .map_err(|err| eprintln!("skipping (headless WGPU init failed): {err}"))
    .ok() else {
        return;
    };
    let mut harness = Harness::new(renderer, Scene::LateShader, 1.0, Keeper::Swapchain(DIRECT));
    let whole = u64::from(WIDTH * HEIGHT);
    // Still frames until every image holds the page drawn with every
    // pipeline: one in a row for each image draws nothing.
    let mut held = 0;
    for frame in 0.. {
        let still = harness.frame(0);
        let settled = still.stats.pipelines_settled();
        held = if settled && still.stats.repainted_pixels == 0 {
            held + 1
        } else {
            0
        };
        if held == SWAPCHAIN_IMAGES {
            break;
        }
        if !settled {
            support::wait_for_background_compiler_idle();
        }
        assert!(frame < 64, "the images never held the still page");
    }
    let shown = harness.frame(1);
    assert!(
        shown.stats.placeholder_draws > 0 && shown.stats.repainted_pixels < whole,
        "the shader's first frame draws its placeholder over a part of the window: {:?}",
        shown.stats
    );
    frames_until_the_shader_is_drawn(&mut harness, 1, |label, stats| {
        assert!(
            stats.repainted_pixels < whole,
            "{label}: an image drew the whole window"
        );
    });
}

// Frames of the page at `step` as it is, each checked by `check`, until the
// shader landed and every image drew it: every frame drawn with every
// pipeline equals the frame drawn whole, and the images end holding the page
// with the shader drawn.
fn frames_until_the_shader_is_drawn(
    harness: &mut Harness,
    step: u32,
    check: impl Fn(&str, &RenderStatsSnapshot),
) {
    let mut settled = 0;
    let mut last = None;
    for index in 0.. {
        let frame = harness.frame(step);
        let label = format!("frame {index} after the stand-in: {:?}", frame.stats.damage);
        check(&label, &frame.stats);
        if frame.stats.pipelines_settled() {
            support::assert_same_bytes(&label, WIDTH, &frame.kept, &frame.direct);
            settled += 1;
            last = Some(frame.stats);
        } else {
            assert!(index < 16, "{label}: the shader never landed");
            settled = 0;
            support::wait_for_background_compiler_idle();
        }
        if settled > 2 * SWAPCHAIN_IMAGES {
            break;
        }
    }
    assert!(
        last.is_some_and(|last| last.repainted_pixels == 0),
        "every image holds the frame with the shader drawn: {last:?}"
    );
}

// A window's first frame draws whole while a shader compiles, its
// placeholder in its place, and each image keeps its frame with the whole
// window marked: a frame over such an image draws what the page changes
// until a pipeline lands, and the image draws whole once after the landing.
// Every frame equals the frame drawn whole, and the images end holding the
// page with the shader drawn.
#[test]
fn a_frame_drawn_whole_with_a_stand_in_is_drawn_whole_again_over_its_image_after_a_landing() {
    let Some((_lock, renderer)) = support::headless_renderer_parts_compiling_in_background_for(
        wgpu::TextureFormat::Rgba8Unorm,
    )
    .map_err(|err| eprintln!("skipping (headless WGPU init failed): {err}"))
    .ok() else {
        return;
    };
    let mut harness = Harness::new(renderer, Scene::EarlyShader, 1.0, Keeper::Swapchain(DIRECT));
    let whole = u64::from(WIDTH * HEIGHT);
    let first = harness.frame(0);
    assert!(
        first.stats.placeholder_draws > 0 && first.stats.repainted_pixels == whole,
        "the window's first frame draws whole with the placeholder: {:?}",
        first.stats
    );
    frames_until_the_shader_is_drawn(&mut harness, 0, |label, stats| {
        assert!(
            stats.kept_stand_in_pixels == 0 || stats.repainted_pixels < whole,
            "{label}: a frame that keeps the stand-ins drew the whole window"
        );
    });
}

// A heavy page whose first frames draw whole with a placeholder while a
// shader compiles, in the images of a swapchain: the frame after the landing
// draws the window into its image once, and the frames into the images that
// hold a frame from before the landing copy it instead of drawing it again.
#[test]
fn images_behind_a_landing_on_a_heavy_page_take_a_copy_of_it() {
    let Some((_lock, renderer)) = support::headless_renderer_parts_compiling_in_background_for(
        wgpu::TextureFormat::Rgba8Unorm,
    )
    .map_err(|err| eprintln!("skipping (headless WGPU init failed): {err}"))
    .ok() else {
        return;
    };
    let mut harness = Harness::new(
        renderer,
        Scene::LayeredEarlyShader,
        1.0,
        Keeper::Swapchain(DIRECT),
    );
    let mut landed = None;
    for index in 0..16 + SWAPCHAIN_IMAGES {
        let frame = harness.frame(0);
        let label = format!("frame {index}: {:?}", frame.stats);
        if !frame.stats.pipelines_settled() {
            assert!(landed.is_none(), "{label}: the shader landed before");
            support::wait_for_background_compiler_idle();
            continue;
        }
        support::assert_same_bytes(&label, WIDTH, &frame.kept, &frame.direct);
        let landing = *landed.get_or_insert(index);
        if (landing + 1..landing + SWAPCHAIN_IMAGES).contains(&index) {
            assert!(
                copies_a_window(&frame.stats) && frame.stats.repainted_pixels == 0,
                "{label}: an image behind the landing drew the window again"
            );
        }
    }
    assert!(landed.is_some(), "the shader landed");
}

// A still page whose first frame draws a placeholder while a shader
// compiles: the frames before the shader lands draw nothing, their image
// still showing the placeholder, and the first frame after the landing
// draws the window again with the shader. Each equals the frame drawn whole
// once no stand-in shows.
#[test]
fn a_still_page_over_a_stand_in_draws_nothing_until_a_pipeline_lands() {
    let Some((_lock, renderer)) = support::headless_renderer_parts_compiling_in_background_for(
        wgpu::TextureFormat::Rgba8Unorm,
    )
    .map_err(|err| eprintln!("skipping (headless WGPU init failed): {err}"))
    .ok() else {
        return;
    };
    let mut harness = Harness::new(renderer, Scene::SlowShader, 1.0, Keeper::Composition);
    let whole = u64::from(WIDTH * HEIGHT);
    let first = harness.frame(0);
    assert!(
        first.stats.placeholder_draws > 0 && first.stats.repainted_pixels == whole,
        "the first frame draws whole with the placeholder: {:?}",
        first.stats
    );
    let mut kept = 0;
    let mut settled = 0;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    for index in 0.. {
        let frame = harness.frame(0);
        let stats = frame.stats;
        let label = format!("frame {index} after the placeholder: {stats:?}");
        if stats.kept_stand_in_pixels > 0 {
            assert_eq!(
                stats.repainted_pixels, 0,
                "{label}: drawn again before a landing"
            );
            kept += 1;
        } else if stats.pipelines_settled() {
            support::assert_same_bytes(&label, WIDTH, &frame.kept, &frame.direct);
            if settled > 0 {
                assert_eq!(
                    stats.repainted_pixels, 0,
                    "{label}: drawn again after the landing"
                );
            }
            settled += 1;
        }
        if settled == 3 {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "{label}: the shader never landed"
        );
    }
    assert!(kept > 0, "no frame came before the shader landed");
}

#[test]
fn a_settled_frame_after_a_pipeline_replaces_a_stand_in_draws_nothing_next() {
    let Some((_lock, renderer)) = support::headless_renderer_parts_compiling_in_background_for(
        wgpu::TextureFormat::Rgba8Unorm,
    )
    .map_err(|err| eprintln!("skipping (headless WGPU init failed): {err}"))
    .ok() else {
        return;
    };
    let mut harness = Harness::new(renderer, Scene::EarlyShader, 1.0, Keeper::Composition);
    let whole = u64::from(WIDTH * HEIGHT);
    let first = harness.frame(0);
    assert!(
        first.stats.placeholder_draws > 0 && first.stats.repainted_pixels == whole,
        "first frame draws whole with the placeholder: {:?}",
        first.stats
    );
    support::wait_for_background_compiler_idle();
    let replaced = harness.frame(0);
    assert!(
        replaced.stats.pipelines_settled(),
        "frame after background compiler settles must replace stand-ins: {:?}",
        replaced.stats
    );
    support::assert_same_bytes("replaced frame", WIDTH, &replaced.kept, &replaced.direct);
    for index in 0..3 {
        let still = harness.frame(0);
        let label = format!("still frame {index} after replacement: {:?}", still.stats);
        assert!(still.stats.pipelines_settled(), "{label}");
        assert_eq!(still.stats.repainted_pixels, 0, "{label}: drawn again");
        assert_eq!(
            still.stats.kept_stand_in_pixels, 0,
            "{label}: stand-in kept"
        );
        support::assert_same_bytes(&label, WIDTH, &still.kept, &still.direct);
    }
}

// A still page whose first frames draw a stand-in while a shader compiles,
// in images that come cleared: the renderer keeps a copy from the first
// small change after the shader landed, and no frame after that draws the
// window again. A frame drawn whole over a stand-in is no change of the
// page that would skip working out the damage of the frames after it.
#[test]
fn a_still_page_over_stand_ins_draws_nothing_once_it_keeps_a_copy() {
    let Some((_lock, renderer)) = support::headless_renderer_parts_compiling_in_background_for(
        wgpu::TextureFormat::Rgba8Unorm,
    )
    .map_err(|err| eprintln!("skipping (headless WGPU init failed): {err}"))
    .ok() else {
        return;
    };
    let mut harness = Harness::new(renderer, Scene::EarlyShader, 1.0, Keeper::Cleared);
    let mut landed = None;
    let mut copied = None;
    for index in 0..16 {
        let frame = harness.frame(0);
        let label = format!("frame {index}: {:?}", frame.stats);
        if !frame.stats.pipelines_settled() {
            support::wait_for_background_compiler_idle();
            continue;
        }
        support::assert_same_bytes(&label, WIDTH, &frame.kept, &frame.direct);
        landed.get_or_insert(index);
        if copied.is_some() {
            assert_eq!(frame.stats.repainted_pixels, 0, "{label}: drawn again");
        } else if copies_a_window(&frame.stats) {
            copied = Some(index);
        }
    }
    let landed = landed.expect("the shader landed");
    let copied = copied.expect("the renderer kept a copy");
    assert!(
        copied <= landed + START_FRAMES + COPY_AFTER,
        "the copy started at frame {copied}, the shader landed at frame {landed}"
    );
}

// A browser draws a shape with the universal pipeline until the shape's own
// pipeline compiled in the background, and the two draw the same bytes: the
// images that hold the universal pipeline's draws hold the final picture,
// so the frames after the landing draw nothing. A placeholder draws other
// pixels, and the frame after its pipeline lands draws it again
// (`a_still_page_over_a_stand_in_draws_nothing_until_a_pipeline_lands`).
#[test]
fn a_specialization_landing_over_universal_draws_draws_nothing_again() {
    let Some((_lock, renderer)) =
        support::browser_renderer_parts_for(wgpu::TextureFormat::Rgba8Unorm)
            .map_err(|err| eprintln!("skipping (headless WGPU init failed): {err}"))
            .ok()
    else {
        return;
    };
    let mut harness = Harness::new(renderer, Scene::Gradient, 1.0, Keeper::Swapchain(DIRECT));
    for index in 0..SWAPCHAIN_IMAGES {
        let frame = harness.frame(0);
        assert!(
            index > 0
                || frame.stats.shape_pipeline_fallback_draws > 0
                    && frame.stats.shape_specialized_draws == 0,
            "the universal pipeline draws every shape of the first frame: {:?}",
            frame.stats
        );
    }
    harness.shell.renderer().compile_pipelines_in_background();
    for index in 0..2 * SWAPCHAIN_IMAGES {
        let frame = harness.frame(0);
        let label = format!("frame {index} after the landing: {:?}", frame.stats);
        assert_eq!(frame.stats.repainted_pixels, 0, "{label}: drawn again");
        assert_eq!(
            frame.stats.kept_stand_in_pixels, 0,
            "{label}: stand-ins kept"
        );
        support::assert_same_bytes(&label, WIDTH, &frame.kept, &frame.direct);
    }
    let changed = harness.frame(1);
    assert!(
        changed.stats.shape_specialized_draws > 0
            && changed.stats.shape_pipeline_fallback_draws == 0,
        "a change draws with the shapes' own pipelines: {:?}",
        changed.stats
    );
    support::assert_same_bytes("the change", WIDTH, &changed.kept, &changed.direct);
}

// The step of each frame a check of `keeper` draws: still frames until a
// swapchain's frame compares with the one before, or until images that come
// cleared take frames from the copy, then each step that changes the page.
fn steps(keeper: Keeper) -> impl Iterator<Item = u32> {
    let still = match keeper {
        Keeper::Cleared => CLEARED_START_FRAMES as usize + 1,
        _ => SWAPCHAIN_IMAGES + START_FRAMES as usize + 1,
    };
    std::iter::repeat_n(0, still).chain(1..=STEPS)
}

/// Draws each frame of `scene` twice: over the frame `keeper` holds, which
/// draws its damage, and straight into an image that takes the whole frame.
/// The first must equal the second byte for byte, and what the second
/// changes must lie in the damage the first reports.
fn assert_damage_holds_the_changes_at(scene: Scene, scale: f32, keeper: Keeper) {
    let Some((_lock, renderer)) = renderer() else {
        return;
    };
    let mut harness = Harness::new(renderer, scene, scale, keeper);
    let reach = scene.reach().map(|value| value * scale);
    let whole = u64::from(WIDTH * HEIGHT);
    let mut before: Option<Vec<u8>> = None;
    let (mut partial_frames, mut still_compared) = (0, 0);
    for step in steps(keeper) {
        let frame = harness.frame(step);
        let damage = frame.stats.damage;
        let repainted = frame.stats.repainted_pixels;
        let label = format!("{scene:?} {keeper:?} at {scale}, step {step}, damage {damage:?}");
        support::assert_same_bytes(&label, WIDTH, &frame.kept, &frame.direct);
        if damage == FrameDamage::Untracked {
            // A swapchain image that holds no frame takes the frame whole.
            assert_eq!(repainted, whole, "{label}");
            before = None;
            continue;
        }
        if let Some(before) = &before {
            assert_covers(&label, damage, before, &frame.direct);
        }
        let damaged = match damage {
            FrameDamage::Part(rects) => rects.pixels(),
            _ => whole,
        };
        match keeper {
            Keeper::Composition | Keeper::Texture => {
                assert_eq!(repainted, damaged, "{label}");
            }
            // An image holds a frame a few frames back, so it draws the
            // damages of the frames since too.
            Keeper::Swapchain(_) | Keeper::Copied => {
                assert!(repainted >= damaged, "{label}: {repainted} pixels");
            }
            // Drawn straight into the image, whole, until the renderer keeps
            // a copy.
            Keeper::Cleared => assert!(
                repainted == damaged || repainted == whole,
                "{label}: {repainted} pixels"
            ),
        }
        if before.is_some() {
            if step == 0 {
                // Until the target compares, a frame draws whole.
                if matches!(damage, FrameDamage::Part(_)) {
                    assert!(
                        no_damage(damage),
                        "{label}: a frame that changes nothing reports no damage"
                    );
                    still_compared += 1;
                }
            } else if scene == Scene::MovedPage {
                assert!(
                    matches!(damage, FrameDamage::Full | FrameDamage::Skipped),
                    "{label}: a frame moving the page changes most of the window"
                );
            } else if !matches!(scene, Scene::MovedCaster | Scene::TurnedSurface) {
                assert_within(&label, damage, reach);
                partial_frames += usize::from((1..whole).contains(&repainted));
            }
        }
        before = Some(frame.direct);
    }
    assert!(
        matches!(
            scene,
            Scene::MovedPage | Scene::MovedCaster | Scene::TurnedSurface
        ) || partial_frames > 0,
        "{scene:?} {keeper:?} at {scale}: no frame drew a part of the window"
    );
    assert!(
        still_compared > 0,
        "{scene:?} {keeper:?} at {scale}: no still frame compared with the frame before"
    );
}

// A surface that copies its last picture into an image without one has no
// image that a frame must draw whole but the first, however many frames that
// changed nothing went by since that picture.
#[test]
fn an_image_with_a_copied_picture_takes_the_change_alone() {
    for still_frames in [0, 12] {
        let Some((_lock, renderer)) = renderer() else {
            return;
        };
        let mut harness = Harness::new(renderer, Scene::Shape, 1.0, Keeper::Copied);
        let whole = u64::from(WIDTH * HEIGHT);
        let first = harness.frame(0);
        assert_eq!(first.stats.repainted_pixels, whole);
        for step in 1..SWAPCHAIN_START_FRAMES {
            support::wait_for_background_compiler_idle();
            for _ in 0..still_frames {
                assert!(harness.shell.renderer().shows_scene(WIDTH, HEIGHT));
            }
            let late = harness.frame(step);
            assert!(
                (1..whole).contains(&late.stats.repainted_pixels),
                "image {step} drew {} of {whole} pixels after {still_frames} still frames",
                late.stats.repainted_pixels
            );
            support::assert_same_bytes("the late image", WIDTH, &late.kept, &late.direct);
        }
    }
}

#[test]
fn a_shape_changing_colour() {
    assert_damage_holds_the_changes(Scene::Shape);
}

#[test]
fn an_arc_drawn_at_a_new_angle() {
    assert_damage_holds_the_changes(Scene::Arc);
}

#[test]
fn a_clip_shrinking_around_a_still_fill() {
    assert_damage_holds_the_changes(Scene::ShrunkClip);
}

#[test]
fn a_box_shrinking_around_a_still_child() {
    assert_damage_holds_the_changes(Scene::ShrunkParent);
}

#[test]
fn a_gradient_changing_colour() {
    assert_damage_holds_the_changes(Scene::Gradient);
}

#[test]
fn a_path_changing_size() {
    assert_damage_holds_the_changes(Scene::Star);
}

#[test]
fn a_label_changing_text() {
    assert_damage_holds_the_changes(Scene::Label);
}

#[test]
fn a_status_leaving_a_paragraph() {
    assert_damage_holds_the_changes(Scene::StatusOverParagraph);
}

// A paragraph of more glyphs than a retained run needs, on an opaque ground,
// shows in every frame as in its first: before its status shows, and after
// the status leaves, whether the frame draws whole or over the frame before.
#[test]
fn a_paragraph_shows_as_before_once_its_status_leaves() {
    for keeper in KEEPERS.into_iter().chain([Keeper::Swapchain(UNSAMPLED)]) {
        for scale in SCALES {
            let Some((_lock, renderer)) = renderer() else {
                return;
            };
            let mut harness = Harness::new(renderer, Scene::StatusOverParagraph, scale, keeper);
            let first = harness.frame(0).direct;
            let still = SWAPCHAIN_IMAGES + START_FRAMES as usize;
            let steps = std::iter::repeat_n(0, still).chain(STATUS_STEP + 1..=STATUS_STEP + 3);
            harness.frame(STATUS_STEP);
            for (index, step) in steps.enumerate() {
                let frame = harness.frame(step);
                let label = format!("{keeper:?} at {scale}, frame {index} at step {step}");
                support::assert_same_bytes(
                    &format!("{label}, drawn whole"),
                    WIDTH,
                    &first,
                    &frame.direct,
                );
                support::assert_same_bytes(
                    &format!("{label}, drawn over the frame before"),
                    WIDTH,
                    &first,
                    &frame.kept,
                );
            }
        }
    }
}

#[test]
fn a_label_in_a_lazy_list_changing_text() {
    assert_damage_holds_the_changes(Scene::LazyLabel);
}

#[test]
fn an_image_changing_bitmap() {
    assert_damage_holds_the_changes(Scene::Picture);
}

#[test]
fn a_surface_turning_in_a_3d_scene() {
    assert_damage_holds_the_changes(Scene::TurnedSurface);
}

#[test]
fn a_layer_turning() {
    assert_damage_holds_the_changes(Scene::TurnedLayer);
}

#[test]
fn a_layer_painted_by_a_shader_over_no_content() {
    assert_damage_holds_the_changes(Scene::PaintedLayer);
}

#[test]
fn a_layer_replacing_what_lies_beneath_appearing_and_going() {
    assert_damage_holds_the_changes(Scene::ReplacingLayer);
}

#[test]
fn a_translucent_layer_changing_content() {
    assert_damage_holds_the_changes(Scene::FadedLayer);
}

#[test]
fn a_shape_changing_under_a_blur_pane() {
    assert_damage_holds_the_changes(Scene::UnderBlur);
}

#[test]
fn nested_sibling_layers_changing_beside_a_blur_pane_that_comes_and_goes() {
    assert_damage_holds_the_changes(Scene::NestedSiblings);
}

fn pixel_coord(value: f32, limit: u32) -> usize {
    assert!(
        value >= 0.0 && value < limit as f32,
        "pixel coordinate {value} out of 0..{limit}"
    );
    let coord = (0..limit)
        .rfind(|&index| (index as f32) <= value)
        .expect("pixel coordinate within frame bounds");
    usize::try_from(coord).expect("pixel coordinate fits in usize")
}

// The middle of each half of each child layer of `Scene::NestedSiblings`,
// as the offset of its pixel in a frame at `scale`.
fn sibling_middles(scale: f32) -> impl Iterator<Item = usize> {
    let [x, y, _, height] = SIBLINGS;
    let width = usize::try_from(WIDTH).expect("frame width fits in usize");
    (0..8).map(move |index| {
        let left = x + (index / 4) as f32 * 40.0 + (index / 2 % 2) as f32 * 18.0;
        let top = y + (index % 2) as f32 * height / 2.0;
        let column = pixel_coord((left + 8.0) * scale, WIDTH);
        let row = pixel_coord((top + height / 4.0) * scale, HEIGHT);
        (row * width + column) * 4
    })
}

// The pixel at the middle of each half of each child layer in each frame
// `keeper` keeps of `scene` at `scale`; `None` without a renderer.
fn sibling_pixels(scene: Scene, scale: f32, keeper: Keeper) -> Option<Vec<[u8; 4]>> {
    let (_lock, renderer) = renderer()?;
    let mut harness = Harness::new(renderer, scene, scale, keeper);
    let mut pixels = Vec::new();
    for step in steps(keeper) {
        let frame = harness.frame(step);
        pixels.extend(
            sibling_middles(scale)
                .map(|at| <[u8; 4]>::try_from(&frame.kept[at..at + 4]).expect("a pixel")),
        );
    }
    Some(pixels)
}

// Each child layer of the nested translucent siblings, in the frames whose
// culled walk is taken again whole and in the frames between them, draws
// what its fill drawn flat at the alpha of both its layers draws, and
// nothing in the half its fill leaves empty.
#[test]
fn nested_sibling_layers_draw_each_its_own_fill_through_walks_taken_again() {
    for scale in SCALES {
        for keeper in KEEPERS {
            let (Some(nested), Some(flat)) = (
                sibling_pixels(Scene::NestedSiblings, scale, keeper),
                sibling_pixels(Scene::FlatSiblings, scale, keeper),
            ) else {
                return;
            };
            for (index, (nested, flat)) in nested.iter().zip(&flat).enumerate() {
                assert!(
                    nested.iter().zip(flat).all(|(a, b)| a.abs_diff(*b) <= 3),
                    "{keeper:?} at {scale}, frame {}, half {} of child {}: the layers draw \
                     {nested:?}, the flat fill {flat:?}",
                    index / 8,
                    index % 2,
                    index % 8 / 2
                );
            }
        }
    }
}

#[test]
fn a_shape_changing_under_a_blur_pane_another_pane_reads() {
    assert_damage_holds_the_changes(Scene::UnderBlurUnderBlur);
}

#[test]
fn a_shape_changing_under_liquid_glass() {
    assert_damage_holds_the_changes(Scene::UnderLiquidGlass);
}

#[test]
fn blurred_content_changing() {
    assert_damage_holds_the_changes(Scene::BlurredContent);
}

#[test]
fn a_blurred_shadow_moving() {
    assert_damage_holds_the_changes(Scene::Shadow);
}

#[test]
fn a_shape_appearing_and_going() {
    assert_damage_holds_the_changes(Scene::Appearing);
}

#[test]
fn the_whole_page_moving_one_pixel() {
    assert_damage_holds_the_changes(Scene::MovedPage);
}

// The moved box's reach is not known, so the frame takes every record in
// one walk.
#[test]
fn a_box_holding_a_shadow_caster_moving() {
    assert_damage_holds_the_changes(Scene::MovedCaster);
}

/// The frames of a spinner that turns for as long as it shows, beside two
/// liquid glass panes over a page of cards: once its target holds a frame,
/// each draws only the spinner's part of the window, with a few draws and
/// no glass, and equals the whole frame.
fn assert_spinner_repaints_only_itself(scene: Scene) {
    for keeper in KEEPERS {
        assert_spinner_repaints_only_itself_over(scene, keeper);
    }
}

fn assert_spinner_repaints_only_itself_over(scene: Scene, keeper: Keeper) {
    const PARTIAL_FRAMES: u32 = 50;
    let Some((_lock, renderer)) = renderer() else {
        return;
    };
    let mut harness = Harness::new(renderer, scene, 1.0, keeper);
    let whole_frames = keeper.start_frames();
    let spinner_pixels = (SPINNER[2] * SPINNER[3]) as u64;
    for step in 0..whole_frames + PARTIAL_FRAMES {
        let frame = harness.frame(step);
        let stats = frame.stats;
        let label = format!("{scene:?} {keeper:?} frame {step}: {stats:?}");
        support::assert_same_bytes(&label, WIDTH, &frame.kept, &frame.direct);
        if step < whole_frames {
            continue;
        }
        assert!(
            stats.repainted_pixels <= 4 * spinner_pixels,
            "{label}: the frame drew {} pixels again for a spinner of {spinner_pixels}",
            stats.repainted_pixels
        );
        assert!(
            stats.draw_calls <= CARD_DRAWS,
            "{label}: {} draws",
            stats.draw_calls
        );
        assert_eq!(
            (stats.shader_pixels, stats.blur_pixels),
            (0, 0),
            "{label}: the glass beside the spinner must not shade again"
        );
    }
}

#[test]
fn a_small_endless_animation_drawn_again_repaints_only_its_area() {
    assert_spinner_repaints_only_itself(Scene::Spinner);
}

#[test]
fn a_small_endless_animation_turned_by_its_layer_repaints_only_its_area() {
    assert_spinner_repaints_only_itself(Scene::TurnedSpinner);
}

/// Two small animations far apart, a spinner at the top and a caret at the
/// bottom, draw only their own parts of the window, in a rect each, with
/// few draws and no glass for the panes between them, and every frame
/// equals the whole frame.
#[test]
fn two_small_animations_far_apart_repaint_only_their_areas() {
    const PARTIAL_FRAMES: u32 = 30;
    let changing = (SPINNER[2] * SPINNER[3] + CARET[2] * CARET[3]) as u64;
    for keeper in KEEPERS {
        let Some((_lock, renderer)) = renderer() else {
            return;
        };
        let mut harness = Harness::new(renderer, Scene::SpinnerAndCaret, 1.0, keeper);
        let start = keeper.start_frames();
        for step in 0..start + PARTIAL_FRAMES {
            let frame = harness.frame(step);
            let stats = frame.stats;
            let label = format!("{keeper:?} frame {step}: {stats:?}");
            support::assert_same_bytes(&label, WIDTH, &frame.kept, &frame.direct);
            if step < start {
                continue;
            }
            assert!(
                stats.draw_calls <= CARD_DRAWS,
                "{label}: {} draws",
                stats.draw_calls
            );
            assert_eq!(
                (stats.shader_pixels, stats.blur_pixels),
                (0, 0),
                "{label}: the glass between the two must not shade again"
            );
            let FrameDamage::Part(rects) = stats.damage else {
                panic!("{label}: two small changes report rects");
            };
            assert_eq!(rects.rects().len(), 2, "{label}: a rect for each change");
            assert!(
                stats.repainted_pixels <= 4 * changing,
                "{label}: {} pixels drawn again for {changing} that change",
                stats.repainted_pixels
            );
        }
    }
}

// Ten small changes scattered over the window, as a dashboard's clock,
// counters and spinners change, draw only their own areas: a rect each, a
// small share of the window, in no more passes than the whole frame, and
// every frame equals the whole frame.
#[test]
fn ten_small_changes_scattered_over_the_window_draw_only_their_areas() {
    const PARTIAL_FRAMES: u32 = 6;
    // A spot's 12 by 12 pixels with the 2 past them all around that its
    // area takes.
    const SPOT_AREA: u64 = 16 * 16;
    let spots = SPOT_AREA * SPOTS.len() as u64;
    for keeper in KEEPERS {
        let Some((_lock, renderer)) = renderer() else {
            return;
        };
        let mut harness = Harness::new(renderer, Scene::TenSpots, 1.0, keeper);
        let start = keeper.start_frames();
        let mut whole_pass_pixels = 0;
        let mut before: Option<Vec<u8>> = None;
        for step in 0..start + PARTIAL_FRAMES {
            let frame = harness.frame(step);
            let stats = frame.stats;
            let label = format!("{keeper:?} frame {step}: {stats:?}");
            support::assert_same_bytes(&label, WIDTH, &frame.kept, &frame.direct);
            if step == 0 {
                whole_pass_pixels = stats.pass_pixels;
            }
            if step >= start {
                let FrameDamage::Part(rects) = stats.damage else {
                    panic!("{label}: ten small changes draw a part of the window");
                };
                assert_eq!(
                    rects.rects().len(),
                    SPOTS.len(),
                    "{label}: a rect for each change"
                );
                if let Some(before) = &before {
                    assert_covers(&label, stats.damage, before, &frame.direct);
                }
                assert!(
                    stats.repainted_pixels <= 2 * spots,
                    "{label}: {} pixels drawn again for {spots} that change",
                    stats.repainted_pixels
                );
                assert!(
                    stats.pass_pixels <= whole_pass_pixels,
                    "{label}: {} pass pixels against {whole_pass_pixels} for the whole frame",
                    stats.pass_pixels
                );
            }
            before = Some(frame.direct);
        }
    }
}

// Thirty-six small changes, four more than the renderer keeps rects for:
// past its 32 rects each frame merges the pairs that add the fewest pixels,
// into rects that share no pixel, and every frame equals the whole frame.
// The first two merges take the top row's three close spots, 1,032 pixels
// apart each, as the second merge finds the third spot's cheapest partner
// again once the first took its partner; the other two take spots 68
// points apart, 1,056 pixels each.
#[test]
fn changes_past_the_rect_bound_merge_the_pairs_that_add_the_fewest_pixels() {
    const PARTIAL_FRAMES: u32 = 6;
    const RECTS: usize = 32;
    // A spot's 20 by 20 pixels with the 2 past them all around that its
    // area takes.
    const SPOT_AREA: u64 = 24 * 24;
    // The pixels between two areas 43 and 44 pixels apart.
    const MERGES: u64 = 2 * 43 * 24 + 2 * 44 * 24;
    let spots = many_spots().count() as u64;
    let changing = SPOT_AREA * spots + MERGES;
    for keeper in KEEPERS {
        let Some((_lock, renderer)) = renderer() else {
            return;
        };
        let mut harness = Harness::new(renderer, Scene::ManySpots, 1.0, keeper);
        let start = keeper.start_frames();
        for step in 0..start + PARTIAL_FRAMES {
            let frame = harness.frame(step);
            let stats = frame.stats;
            let label = format!("{keeper:?} frame {step}: {stats:?}");
            support::assert_same_bytes(&label, WIDTH, &frame.kept, &frame.direct);
            if step < start {
                continue;
            }
            let FrameDamage::Part(rects) = stats.damage else {
                panic!("{label}: small changes draw a part of the window");
            };
            let rects = rects.rects();
            assert_eq!(rects.len(), RECTS, "{label}: the rects reach their bound");
            for (at, a) in rects.iter().enumerate() {
                for b in &rects[at + 1..] {
                    assert!(
                        a[0] + a[2] <= b[0]
                            || b[0] + b[2] <= a[0]
                            || a[1] + a[3] <= b[1]
                            || b[1] + b[3] <= a[1],
                        "{label}: rects {a:?} and {b:?} share pixels"
                    );
                }
            }
            assert_eq!(
                stats.repainted_pixels, changing,
                "{label}: the spots and the pixels of the four cheapest merges"
            );
        }
    }
}

// Two 3x3 boxes 148 px apart on one row expand to 7x7 rects with a 141 px gap:
// their bounding box adds 987 pixels (< RECT_COST 1024), yet merging them
// would repaint a 155x7 strip of untouched content. Keep them as two rects.
#[test]
fn two_thin_changes_far_apart_on_one_row_stay_separate() {
    const PARTIAL_FRAMES: u32 = 4;
    const BOX_PIXELS: u64 = 7 * 7;
    for keeper in KEEPERS {
        let Some((_lock, renderer)) = renderer() else {
            return;
        };
        let mut harness = Harness::new(renderer, Scene::ThinRowPair, 1.0, keeper);
        let start = keeper.start_frames();
        for step in 0..start + PARTIAL_FRAMES {
            let frame = harness.frame(step);
            let stats = frame.stats;
            let label = format!("{keeper:?} frame {step}: {stats:?}");
            support::assert_same_bytes(&label, WIDTH, &frame.kept, &frame.direct);
            if step < start {
                continue;
            }
            let FrameDamage::Part(rects) = stats.damage else {
                panic!("{label}: two thin changes must draw a part of the window");
            };
            assert_eq!(
                rects.rects().len(),
                2,
                "{label}: thin rects 141 px apart must not merge across the row"
            );
            assert_eq!(
                stats.repainted_pixels,
                2 * BOX_PIXELS,
                "{label}: only the two 7x7 areas should repaint"
            );
        }
    }
}

#[composable]
fn SwappedSiblings(step: MutableState<u32>) {
    let order = if step.get().is_multiple_of(2) {
        [(1u64, Color::RED), (2u64, Color::BLUE)]
    } else {
        [(2u64, Color::BLUE), (1u64, Color::RED)]
    };
    Box(
        rect_modifier([0.0, 0.0, WIDTH as f32, HEIGHT as f32]),
        BoxSpec::default(),
        move || {
            cranpose_core::key(0u64, || {
                Box(
                    rect_modifier([220.0, 280.0, 60.0, 60.0]).background(Color::GREEN),
                    BoxSpec::default(),
                    || {},
                );
            });
            for (id, color) in order {
                cranpose_core::key(id, || {
                    Box(
                        rect_modifier([20.0, 40.0, 40.0, 40.0]).background(color),
                        BoxSpec::default(),
                        || {},
                    );
                });
            }
        },
    );
}

#[test]
fn grazing_l_shaped_changes_trim_overlap_without_covering_empty_corner() {
    const PARTIAL_FRAMES: u32 = 4;
    const EXACT_UNION_PIXELS: u64 = 84 * 204 + 80 * 84;
    for scene in [Scene::GrazingL, Scene::GrazingCornerL] {
        for keeper in KEEPERS {
            let Some((_lock, renderer)) = renderer() else {
                return;
            };
            let mut harness = Harness::new(renderer, scene, 1.0, keeper);
            let start = keeper.start_frames();
            for step in 0..start + PARTIAL_FRAMES {
                let frame = harness.frame(step);
                let stats = frame.stats;
                let label = format!("{scene:?} {keeper:?} frame {step}: {stats:?}");
                support::assert_same_bytes(&label, WIDTH, &frame.kept, &frame.direct);
                if step < start {
                    continue;
                }
                let FrameDamage::Part(rects) = stats.damage else {
                    panic!("{label}: grazing L-shaped changes must stay partial");
                };
                let slice = rects.rects();
                for (at, a) in slice.iter().enumerate() {
                    for b in &slice[at + 1..] {
                        assert!(
                            a[0] + a[2] <= b[0]
                                || b[0] + b[2] <= a[0]
                                || a[1] + a[3] <= b[1]
                                || b[1] + b[3] <= a[1],
                            "{label}: damage rects overlap: {a:?} vs {b:?}"
                        );
                    }
                }
                assert!(
                    stats.repainted_pixels <= EXACT_UNION_PIXELS + 512,
                    "{label}: expected trimmed L damage near {EXACT_UNION_PIXELS} px, got {}",
                    stats.repainted_pixels
                );
            }
        }
    }
}

#[test]
fn swapping_two_overlapping_siblings_skips_distant_sibling() {
    const PARTIAL_FRAMES: u32 = 4;
    const SWAP_AREA_PIXELS: u64 = 44 * 44;
    for keeper in KEEPERS {
        let Some((_lock, renderer)) = renderer() else {
            return;
        };
        let mut harness = Harness::new(renderer, Scene::SwappedSiblings, 1.0, keeper);
        let start = keeper.start_frames();
        for step in 0..start + PARTIAL_FRAMES {
            let frame = harness.frame(step);
            let stats = frame.stats;
            let label = format!("{keeper:?} frame {step}: {stats:?}");
            support::assert_same_bytes(&label, WIDTH, &frame.kept, &frame.direct);
            if step < start {
                continue;
            }
            let FrameDamage::Part(_) = stats.damage else {
                panic!("{label}: sibling swap must stay partial");
            };
            assert_eq!(
                stats.repainted_pixels, SWAP_AREA_PIXELS,
                "{label}: only the swapped overlapping square should repaint"
            );
        }
    }
}

/// A page that moves for long enough that its target stops summarizing for
/// a while, and lets its summaries go, and then holds still: once it
/// summarizes again a frame reports no damage, and every frame equals the
/// whole frame.
#[test]
fn a_page_holding_still_after_moving_for_long_reports_its_damage_again() {
    const MOVING: u32 = 40;
    const STILL: u32 = 300;
    for keeper in KEEPERS {
        let Some((_lock, renderer)) = renderer() else {
            return;
        };
        let mut harness = Harness::new(renderer, Scene::MovedPage, 1.0, keeper);
        let mut still_damage = None;
        for index in 0..MOVING + STILL {
            let step = index.min(MOVING);
            let frame = harness.frame(step);
            let label = format!("{keeper:?} frame {index}: {:?}", frame.stats);
            support::assert_same_bytes(&label, WIDTH, &frame.kept, &frame.direct);
            if index > MOVING && matches!(frame.stats.damage, FrameDamage::Part(_)) {
                still_damage = Some(frame.stats.damage);
                break;
            }
        }
        assert!(
            still_damage.is_some_and(no_damage),
            "{keeper:?}: a still frame after the page moved reports no damage, not {still_damage:?}"
        );
    }
}

/// A target that keeps losing the frame it kept, here to a screenshot
/// between its frames as to a stand-in drawn while a pipeline compiles,
/// summarizes less and less often, and every frame equals the whole frame.
#[test]
fn a_target_that_keeps_losing_its_frame_summarizes_less_and_less_often() {
    const FRAMES: u32 = 40;
    let Some((_lock, renderer)) = renderer() else {
        return;
    };
    let mut harness = Harness::new(renderer, Scene::Shape, 1.0, Keeper::Composition);
    let mut summarized = 0;
    for step in 0..FRAMES {
        let frame = harness.frame(step);
        let label = format!("frame {step}: {:?}", frame.stats.damage);
        support::assert_same_bytes(&label, WIDTH, &frame.kept, &frame.direct);
        summarized += u32::from(frame.stats.damage != FrameDamage::Skipped);
        harness
            .shell
            .renderer()
            .capture_frame(WIDTH, HEIGHT)
            .expect("the screenshot renders");
    }
    assert!(
        summarized * 4 <= FRAMES,
        "{summarized} of {FRAMES} frames summarized"
    );
}

/// Whether the frame copied a whole window, between an image that comes
/// cleared and the renderer's copy of the frame.
fn copies_a_window(stats: &RenderStatsSnapshot) -> bool {
    stats.copy_pixels >= u64::from(WIDTH * HEIGHT)
}

/// The bytes of the renderer's copy of a window.
const COPY_BYTES: u64 = WIDTH as u64 * HEIGHT as u64 * 4;

// Draws still frames into images that come cleared until the renderer keeps a
// copy and a frame draws nothing over it: the pooled bytes then. The first
// frame is a start's first picture and waits for no copy.
fn keep_a_copy(harness: &mut Harness) -> u64 {
    let mut pool = 0;
    for index in 0..=CLEARED_START_FRAMES {
        let frame = harness.frame(0);
        let stats = frame.stats;
        let label = format!("still frame {index}: {stats:?}");
        support::assert_same_bytes(&label, WIDTH, &frame.kept, &frame.direct);
        assert_eq!(copies_a_window(&stats), index >= START_FRAMES, "{label}");
        pool = stats.offscreen_pool_bytes;
    }
    pool
}

/// An image that comes cleared takes the frame from the renderer's copy
/// once a few frames in a row changed a small part of the window; the first
/// frame that moves the whole page draws straight into the image again, and
/// the copy's window of memory goes.
#[test]
fn an_image_that_comes_cleared_lets_the_copy_go_when_the_whole_window_changes() {
    let Some((_lock, renderer)) = renderer() else {
        return;
    };
    let mut harness = Harness::new(renderer, Scene::MovedPage, 1.0, Keeper::Cleared);
    let pool = keep_a_copy(&mut harness);
    let frame = harness.frame(1);
    let stats = frame.stats;
    let label = format!("the page moved: {stats:?}");
    support::assert_same_bytes(&label, WIDTH, &frame.kept, &frame.direct);
    assert_eq!(stats.repainted_pixels, u64::from(WIDTH * HEIGHT), "{label}");
    assert!(!copies_a_window(&stats), "{label}: drawn straight in");
    assert_eq!(stats.offscreen_pool_bytes, pool - COPY_BYTES, "{label}");
}

/// The renderer lets go of the copy it keeps for images that come cleared
/// when the runtime says the app holds still: the next frames draw whole
/// straight into their images, and a few small changes later the renderer
/// keeps a copy again.
#[test]
fn an_image_that_comes_cleared_lets_the_copy_go_while_the_app_holds_still() {
    let Some((_lock, renderer)) = renderer() else {
        return;
    };
    let mut harness = Harness::new(renderer, Scene::Shape, 1.0, Keeper::Cleared);
    let pool = keep_a_copy(&mut harness);
    harness.shell.renderer().release_kept_copy();
    for index in 0..=COPY_AFTER {
        let frame = harness.frame(0);
        let stats = frame.stats;
        let label = format!("frame {index} after the app held still: {stats:?}");
        support::assert_same_bytes(&label, WIDTH, &frame.kept, &frame.direct);
        let whole = index < COPY_AFTER;
        let expected = if whole { u64::from(WIDTH * HEIGHT) } else { 0 };
        assert_eq!(stats.repainted_pixels, expected, "{label}");
        assert_eq!(copies_a_window(&stats), index + 1 >= COPY_AFTER, "{label}");
        if index + 1 < COPY_AFTER {
            assert_eq!(stats.offscreen_pool_bytes, pool - COPY_BYTES, "{label}");
        }
    }
}

/// A page that costs less drawn whole than copied, a spinner over the
/// background alone, draws straight into images that come cleared, keeps no
/// copy, and summarizes seldom: two frames, the one compared with and the
/// one comparing, at the start and after each skip of 4, 16 and 64 frames.
#[test]
fn a_light_page_draws_whole_into_images_that_come_cleared() {
    const FRAMES: u32 = 200;
    const SUMMARIZED: u32 = 2 * 4;
    let Some((_lock, renderer)) = renderer() else {
        return;
    };
    let mut harness = Harness::new(renderer, Scene::BareSpinner, 1.0, Keeper::Cleared);
    let mut summarized = 0;
    for step in 0..FRAMES {
        let frame = harness.frame(step);
        let stats = frame.stats;
        let label = format!("frame {step}: {stats:?}");
        support::assert_same_bytes(&label, WIDTH, &frame.kept, &frame.direct);
        assert_eq!(stats.repainted_pixels, u64::from(WIDTH * HEIGHT), "{label}");
        assert!(!copies_a_window(&stats), "{label}: no copy");
        summarized += u32::from(stats.damage != FrameDamage::Skipped);
    }
    assert!(
        summarized <= SUMMARIZED,
        "{summarized} of {FRAMES} frames summarized"
    );
}

// How the first frames of a start draw: those that draw the whole window,
// and whether the first one and the last one copied a window.
struct Start {
    drawn_whole: u32,
    first_copies: bool,
    last_copies: bool,
}

// The first `frames` steps of `scene` over `keeper`, each changing a small
// part of the page, the swapchain handing out the images of `order` first.
fn start(scene: Scene, keeper: Keeper, order: &'static [usize], frames: u32) -> Option<Start> {
    let (_lock, renderer) = renderer()?;
    let mut harness = Harness::new(renderer, scene, 1.0, keeper);
    harness.order = order;
    let whole = u64::from(WIDTH * HEIGHT);
    let mut start = Start {
        drawn_whole: 0,
        first_copies: false,
        last_copies: false,
    };
    for step in 0..frames {
        let frame = harness.frame(step);
        let label = format!("step {step}: {:?}", frame.stats);
        support::assert_same_bytes(&label, WIDTH, &frame.kept, &frame.direct);
        start.drawn_whole += u32::from(frame.stats.repainted_pixels == whole);
        start.last_copies = copies_a_window(&frame.stats);
        if step == 0 {
            start.first_copies = start.last_copies;
        }
    }
    Some(start)
}

// A heavy page draws its first frame whole and copies it into the swapchain
// images that arrive holding no frame; once every image holds a frame,
// frames draw what they change straight into their images and the copy goes.
#[test]
fn a_start_draws_a_heavy_page_whole_once_into_a_swapchain() {
    let frames = 4 * SWAPCHAIN_START_FRAMES;
    if let Some(start) = start(Scene::Shape, Keeper::Swapchain(DIRECT), &[], frames) {
        assert_eq!(start.drawn_whole, START_FRAMES);
        assert!(start.first_copies, "the first frame is kept for the next");
        assert!(!start.last_copies, "the copy goes");
    }
}

// A page that costs more drawn whole than copied, but too little to pay for
// a copy that no frame may need, draws its first frame straight into its
// image. The second frame changes a part of the window: it draws whole for
// the images that follow, and the third image takes the copy.
#[test]
fn a_start_copies_a_page_of_medium_weight_from_its_second_frame() {
    let frames = 4 * SWAPCHAIN_START_FRAMES;
    if let Some(start) = start(Scene::SparseGrid, Keeper::Swapchain(DIRECT), &[], frames) {
        assert!(!start.first_copies, "the first frame keeps no copy");
        assert_eq!(start.drawn_whole, START_FRAMES + 1);
        assert!(!start.last_copies, "the copy goes");
    }
}

// The one texture of a caller holds the frame before, so no frame copies the
// window, a heavy page's first one included.
#[test]
fn a_kept_texture_takes_its_frames_without_a_copy() {
    for scene in [Scene::Shape, Scene::SparseGrid, Scene::MovedPage] {
        let Some((_lock, renderer)) = renderer() else {
            return;
        };
        let mut harness = Harness::new(renderer, scene, 1.0, Keeper::Texture);
        for step in 0..STEPS {
            let frame = harness.frame(step);
            let label = format!("{scene:?} step {step}: {:?}", frame.stats);
            support::assert_same_bytes(&label, WIDTH, &frame.kept, &frame.direct);
            assert!(!copies_a_window(&frame.stats), "{label}");
        }
    }
}

// The frame that draws a heavy page again after a pipeline landed has no other
// image to catch up, so it takes no copy either.
#[test]
fn a_kept_texture_takes_no_copy_after_a_landing() {
    let Some((_lock, renderer)) = support::headless_renderer_parts_compiling_in_background_for(
        wgpu::TextureFormat::Rgba8Unorm,
    )
    .map_err(|err| eprintln!("skipping (headless WGPU init failed): {err}"))
    .ok() else {
        return;
    };
    let mut harness = Harness::new(renderer, Scene::LayeredEarlyShader, 1.0, Keeper::Texture);
    frames_until_the_shader_is_drawn(&mut harness, 0, |label, stats| {
        assert!(!copies_a_window(stats), "{label}");
    });
}

// A page of medium weight changes the whole window under a placeholder until
// every swapchain image holds one. Once the shader landed each image draws the
// window whole: no frame takes a copy or its window of memory.
#[test]
fn images_behind_a_landing_on_a_page_of_medium_weight_draw_it_whole() {
    let Some((_lock, renderer)) = support::headless_renderer_parts_compiling_in_background_for(
        wgpu::TextureFormat::Rgba8Unorm,
    )
    .map_err(|err| eprintln!("skipping (headless WGPU init failed): {err}"))
    .ok() else {
        return;
    };
    let keeper = Keeper::Swapchain(DIRECT);
    let mut harness = Harness::new(renderer, Scene::FadingGridUnderShader, 1.0, keeper);
    for _ in 0..2 * SWAPCHAIN_START_FRAMES {
        harness.frame(0);
        support::wait_for_background_compiler_idle();
    }
    let compiles = CompileHoldGuard::install();
    for step in 1..=SWAPCHAIN_START_FRAMES {
        let stats = harness.frame(step).stats;
        assert!(stats.placeholder_draws > 0, "step {step}: {stats:?}");
    }
    drop(compiles);
    support::wait_for_background_compiler_idle();
    frames_until_the_shader_is_drawn(&mut harness, SWAPCHAIN_START_FRAMES, |label, stats| {
        assert!(!copies_a_window(stats), "copied a window: {label}");
        let held = stats.offscreen_pool_bytes;
        assert!(held < COPY_BYTES, "holds {held} bytes: {label}");
    });
}

// A page of medium weight whose every frame changes the whole window: no
// frame of its start pays for a copy.
#[test]
fn a_start_that_changes_the_whole_window_copies_nothing() {
    let Some((_lock, renderer)) = renderer() else {
        return;
    };
    let mut harness = Harness::new(renderer, Scene::FadingGrid, 1.0, Keeper::Swapchain(DIRECT));
    for step in 0..2 * SWAPCHAIN_START_FRAMES {
        let frame = harness.frame(step);
        let label = format!("step {step}: {:?}", frame.stats);
        support::assert_same_bytes(&label, WIDTH, &frame.kept, &frame.direct);
        assert_eq!(
            (frame.stats.copy_pixels, frame.stats.offscreen_pool_bytes),
            (0, 0),
            "{label}"
        );
    }
}

// Into images that come cleared, a page with many small non-overlapping items
// keeps a composition copy and repaints only the spot that changes.
#[test]
fn a_sparse_many_item_page_keeps_a_copy_into_cleared_images() {
    let Some((_lock, renderer)) = renderer() else {
        return;
    };
    let mut harness = Harness::new(renderer, Scene::SparseGrid, 1.0, Keeper::Cleared);
    let whole = u64::from(WIDTH * HEIGHT);
    for step in 0..6u32 {
        let frame = harness.frame(step);
        let label = format!("step {step}: {:?}", frame.stats);
        support::assert_same_bytes(&label, WIDTH, &frame.kept, &frame.direct);
        if step >= CLEARED_START_FRAMES {
            assert!(
                frame.stats.repainted_pixels < whole,
                "{label}: expected partial repaint into kept copy"
            );
            assert!(
                copies_a_window(&frame.stats),
                "{label}: expected composition copy into cleared image"
            );
        }
    }
}

// A start draws a page of up to 6,000 items whole twice for images that come
// cleared: its first frame keeps no copy, and the second one, which changes a
// spot, takes it. It draws a heavier page whole once and keeps that frame.
#[test]
fn a_start_draws_a_page_past_six_thousand_items_whole_once_for_cleared_images() {
    for (rows, drawn_whole) in [(59, CLEARED_START_FRAMES), (61, START_FRAMES)] {
        let Some(start) = start(Scene::DotRows(rows), Keeper::Cleared, &[], 4) else {
            return;
        };
        assert_eq!(start.drawn_whole, drawn_whole, "{rows} rows");
        assert_eq!(
            start.first_copies,
            drawn_whole == START_FRAMES,
            "{rows} rows"
        );
        assert!(start.last_copies, "{rows} rows: each image takes the copy");
    }
}

// A page that costs less drawn whole than copied draws whole once into
// each image of its swapchain, as each arrives holding no frame, and keeps
// no copy.
#[test]
fn a_start_draws_a_light_page_whole_into_each_swapchain_image() {
    let frames = 4 * SWAPCHAIN_START_FRAMES;
    if let Some(start) = start(Scene::BareSpinner, Keeper::Swapchain(DIRECT), &[], frames) {
        assert_eq!(start.drawn_whole, SWAPCHAIN_START_FRAMES);
        assert!(!start.last_copies);
    }
}

// A swapchain that hands an image out again before it hands out its last
// one, as a Metal layer that makes its drawables as frames need them does,
// still copies the frame into the last one.
#[test]
fn a_swapchain_that_hands_out_its_last_image_late_takes_the_copy() {
    let frames = 4 * SWAPCHAIN_START_FRAMES;
    if let Some(start) = start(
        Scene::Shape,
        Keeper::Swapchain(DIRECT),
        &[0, 1, 0, 2],
        frames,
    ) {
        assert_eq!(start.drawn_whole, START_FRAMES);
        assert!(!start.last_copies, "the copy goes");
    }
}

// A swapchain that never hands out one of its images lets the copy go
// after as many frames as it holds images: frames then draw what they
// change straight into their images.
#[test]
fn a_swapchain_that_never_hands_out_an_image_lets_the_copy_go() {
    const FRAMES: u32 = 12;
    const TWO_IMAGES: [usize; FRAMES as usize] = [0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1];
    if let Some(start) = start(Scene::Shape, Keeper::Swapchain(DIRECT), &TWO_IMAGES, FRAMES) {
        assert_eq!(start.drawn_whole, START_FRAMES);
        assert!(!start.last_copies, "the copy goes");
    }
}

// A target that keeps its frame draws whole once, with nothing to draw
// over; every frame after draws what it changes.
#[test]
fn a_start_draws_a_kept_target_whole_once() {
    if let Some(Start { drawn_whole, .. }) = start(Scene::Shape, Keeper::Composition, &[], 8) {
        assert_eq!(drawn_whole, START_FRAMES);
    }
}

// A Metal layer cycles two of its three drawables while frames keep up, and
// hands out the third once the window server holds both. The third comes back
// after more frames than the renderer keeps the damage of each: it draws what
// changed since its frame, the top line and the cursor's row, as rects of
// their own. A still frame meanwhile, which the surface already shows, takes
// no image and leaves that so.
#[test]
fn a_swapchain_image_back_after_many_frames_draws_what_changed_since_its_frame() {
    const AWAY: u32 = 20;
    const FRAMES: u32 = SWAPCHAIN_START_FRAMES + AWAY + 1;
    const ORDER: [usize; FRAMES as usize] = {
        let mut order = [0; FRAMES as usize];
        let mut frame = 0;
        while frame < FRAMES as usize {
            order[frame] = if frame < SWAPCHAIN_IMAGES {
                frame
            } else {
                frame % 2
            };
            frame += 1;
        }
        order[FRAMES as usize - 1] = SWAPCHAIN_IMAGES - 1;
        order
    };
    let reach: f32 = [around(CLOCK, 8.0), around(CURSOR_ROW, 8.0)]
        .iter()
        .map(|[_, _, width, height]| width * height)
        .sum();
    for still_at in [None, Some(SWAPCHAIN_START_FRAMES + AWAY / 2)] {
        let Some((_lock, renderer)) = renderer() else {
            return;
        };
        let mut harness = Harness::new(renderer, Scene::WallCursor, 1.0, Keeper::Swapchain(DIRECT));
        harness.order = &ORDER;
        let mut last = None;
        for step in 0..FRAMES {
            let frame = harness.frame(step);
            let label = format!("step {step}, a still frame at {still_at:?}");
            support::assert_same_bytes(&label, WIDTH, &frame.kept, &frame.direct);
            last = Some(frame.stats);
            if still_at == Some(step) {
                harness.update(step);
                assert!(
                    harness.shell.renderer().shows_scene(WIDTH, HEIGHT),
                    "{label}: the surface shows the still frame"
                );
            }
        }
        let stats = last.expect("frames were drawn");
        assert!(
            stats.repainted_pixels as f32 <= reach,
            "a still frame at {still_at:?}: the image back draws the line and the row, \
             {reach} pixels at most: {stats:?}"
        );
    }
}

/// Once every image of a swapchain holds the frame, a frame that changes
/// nothing draws nothing.
#[test]
fn a_swapchain_image_that_holds_the_frame_draws_nothing() {
    let Some((_lock, renderer)) = renderer() else {
        return;
    };
    let mut harness = Harness::new(renderer, Scene::Shape, 1.0, Keeper::Swapchain(DIRECT));
    let still = (0..3 * SWAPCHAIN_IMAGES).map(|_| 2);
    let mut last = None;
    for step in (0..2).chain(still) {
        let frame = harness.frame(step);
        support::assert_same_bytes(&format!("step {step}"), WIDTH, &frame.kept, &frame.direct);
        last = Some(frame.stats);
    }
    let stats = last.expect("frames were drawn");
    assert_eq!(
        (stats.repainted_pixels, stats.draw_calls),
        (0, 0),
        "a still frame into an image that holds it: {stats:?}"
    );
}

/// A swapchain whose images cannot be read as textures takes the frame with
/// glass through the composition target, which copies it into its image.
// That frame and the next draw whole. The frame after them skips working out
// its damage. The frame after the skip draws whole. Then each frame changes
// the shape alone. The images draw the whole window until each holds a frame
// after those four.
#[test]
fn a_frame_copied_into_a_swapchain_image_between_frames_drawn_into_it() {
    let Some(after) = swapchain_frames_after_the_glass(UNSAMPLED, true) else {
        return;
    };
    let damages: Vec<FrameDamage> = after[..4].iter().map(|stats| stats.damage).collect();
    assert_eq!(
        damages,
        [
            FrameDamage::Full,
            FrameDamage::Full,
            FrameDamage::Skipped,
            FrameDamage::Full
        ],
        "the frame with glass and the frames after it draw whole"
    );
    assert_eq!(
        part_pixels(&after[4..]),
        [Some(SHAPE_PIXELS); 3],
        "the frames after those change the shape alone"
    );
    let whole = u64::from(WIDTH * HEIGHT);
    assert_eq!(
        repainted_pixels(&after),
        [whole, whole, whole, whole, whole, whole, SHAPE_PIXELS],
        "the images draw again what the frames since theirs changed"
    );
}

// The pixels of the shape of `Scene::GlassOnce` that changes every frame.
const SHAPE_PIXELS: u64 = 784;
// The pixels of the pane of `Scene::GlassOnce`, which hold the shape.
const PANE_PIXELS: u64 = 21_216;
// The pixels the pane reads and writes.
const PANE_CAPTURE_PIXELS: u64 = 25_056;

// The pixels of each frame's damage that is a part of the window; `None` for
// a frame that draws whole or skips working out its damage.
fn part_pixels(frames: &[RenderStatsSnapshot]) -> Vec<Option<u64>> {
    frames
        .iter()
        .map(|stats| match &stats.damage {
            FrameDamage::Part(rects) => Some(rects.pixels()),
            _ => None,
        })
        .collect()
}

// The pixels each frame drew into its image.
fn repainted_pixels(frames: &[RenderStatsSnapshot]) -> Vec<u64> {
    frames.iter().map(|stats| stats.repainted_pixels).collect()
}

/// The swapchain hands the image for the frame with glass out without the
/// frame it held, as after a failed present.
// The culled first walk of that frame takes the new pane's backdrop. A later
// walk then takes every record. The captures of its backdrops widen the
// frame's damage to all the pane reads and writes. The frame after it takes
// the pane away. Each image draws again what the frames since its own
// changed, the image of the frame with glass the whole window.
#[test]
fn a_swapchain_image_handed_out_without_its_frame() {
    let Some(after) = swapchain_frames_after_the_glass(DIRECT, false) else {
        return;
    };
    let shape = Some(SHAPE_PIXELS);
    assert_eq!(
        part_pixels(&after),
        [
            Some(PANE_CAPTURE_PIXELS),
            Some(PANE_PIXELS),
            shape,
            shape,
            shape,
            shape,
            shape
        ],
        "the frame with glass changes what the pane reads and writes"
    );
    let whole = u64::from(WIDTH * HEIGHT);
    assert_eq!(
        repainted_pixels(&after),
        [
            whole,
            PANE_CAPTURE_PIXELS,
            PANE_CAPTURE_PIXELS,
            PANE_PIXELS,
            SHAPE_PIXELS,
            SHAPE_PIXELS,
            SHAPE_PIXELS
        ],
        "the images draw again what the frames since theirs changed"
    );
}

/// Draws [`Scene::GlassOnce`] into a swapchain of `usage` whose image for the
/// frame with glass holds the frame drawn into it before only when
/// `glass_image_kept`. No frame after the glass draws over that image as if
/// it held the frame drawn into it before the glass, and once the images
/// hold frames the history follows again, frames draw a part of the window
/// again.
// Returns the statistics of the frame with glass and of the frames after
// it; `None` without a renderer.
fn swapchain_frames_after_the_glass(
    usage: wgpu::TextureUsages,
    glass_image_kept: bool,
) -> Option<Vec<RenderStatsSnapshot>> {
    let (_lock, renderer) = renderer()?;
    let mut harness = Harness::new(renderer, Scene::GlassOnce, 1.0, Keeper::Swapchain(usage));
    if !glass_image_kept {
        harness.unkept = Some(GLASS_STEP as usize);
    }
    let whole = u64::from(WIDTH * HEIGHT);
    let (mut partial_before, mut partial_after) = (0, 0);
    let mut after = Vec::new();
    for step in 0..=GLASS_STEP + 2 * SWAPCHAIN_IMAGES as u32 {
        let frame = harness.frame(step);
        let label = format!("step {step}: {:?}", frame.stats);
        support::assert_same_bytes(&label, WIDTH, &frame.kept, &frame.direct);
        let partial = usize::from((1..whole).contains(&frame.stats.repainted_pixels));
        match step.cmp(&GLASS_STEP) {
            std::cmp::Ordering::Less => partial_before += partial,
            std::cmp::Ordering::Equal => {}
            std::cmp::Ordering::Greater => partial_after += partial,
        }
        if step >= GLASS_STEP {
            after.push(frame.stats);
        }
    }
    assert!(
        partial_before > 0 && partial_after > 0,
        "frames draw a part of the window before the glass ({partial_before}) and after it \
         ({partial_after})"
    );
    Some(after)
}

const OVERLAY: Rect = Rect {
    x: 200.0,
    y: 300.0,
    width: 60.0,
    height: 40.0,
};
const DOT: Rect = Rect {
    x: 20.0,
    y: 20.0,
    width: 10.0,
    height: 10.0,
};

fn rect_array(rect: Rect) -> [f32; 4] {
    [rect.x, rect.y, rect.width, rect.height]
}

fn page_with_dot(dot: Color) -> LayerNode {
    support::page_graph(
        WIDTH,
        HEIGHT,
        vec![
            support::solid_rect(
                Rect {
                    x: 0.0,
                    y: 0.0,
                    width: WIDTH as f32,
                    height: HEIGHT as f32,
                },
                Color(0.1, 0.1, 0.2, 1.0),
            ),
            RenderNode::DrawRun(DrawRunNode::for_command(
                PrimitivePhase::BeforeChildren,
                Some(DrawCommandId {
                    node_id: NodeId(5),
                    command_index: 0,
                    placement: DrawPlacement::Behind,
                }),
                vec![DrawPrimitive::Rect {
                    rect: DOT,
                    brush: Brush::solid(dot),
                    stroke: None,
                }],
            )),
        ],
    )
}

fn overlay_layer() -> LayerNode {
    support::layer_node(
        None,
        WIDTH as f32,
        HEIGHT as f32,
        vec![support::solid_rect(OVERLAY, Color(0.9, 0.9, 0.2, 1.0))],
    )
}

/// The page with a dot of `dot` under `overlay`, displayed in the composed
/// image and then in the direct one: the composed frame's damage and the
/// two images' texels.
fn overlay_frame(
    renderer: &mut support::LockedRenderer,
    images: &[Image; 2],
    overlay: Option<LayerNode>,
    dot: Color,
) -> (FrameDamage, Vec<u8>, Vec<u8>) {
    renderer.set_overlay_tree(overlay);
    renderer.scene_mut().describe(&page_with_dot(dot));
    let [composed, direct] = images.each_ref().map(|image| {
        renderer
            .display_into(&image.texture, &image.view)
            .expect("the frame renders")
    });
    (composed.0.damage, composed.1, direct.1)
}

#[test]
fn an_overlay_appearing_and_going() {
    let mut renderer =
        match support::headless_renderer_with_display_format(wgpu::TextureFormat::Rgba8Unorm) {
            Ok(renderer) => renderer,
            Err(err) => {
                eprintln!("skipping (headless WGPU init failed): {err}");
                return;
            }
        };
    let device = renderer.try_device().expect("device").clone();
    let images = [COMPOSED, DIRECT].map(|usage| {
        let (texture, view) = support::render_target(
            &device,
            WIDTH,
            HEIGHT,
            wgpu::TextureFormat::Rgba8Unorm,
            usage,
        );
        Image { texture, view }
    });
    let red = Color(0.9, 0.2, 0.2, 1.0);
    let mut before = Vec::new();
    for _ in 0..START_FRAMES {
        (_, _, before) = overlay_frame(&mut renderer, &images, None, red);
    }
    let overlay = around(rect_array(OVERLAY), 8.0);
    let dot = around(rect_array(DOT), 8.0);
    let frames = [
        (Some(overlay_layer()), red, overlay, "overlay shown"),
        (
            Some(overlay_layer()),
            Color::WHITE,
            dot,
            "page changed under it",
        ),
        (None, Color::WHITE, overlay, "overlay gone"),
    ];
    for (shown, colour, reach, label) in frames {
        let (damage, drawn, whole) = overlay_frame(&mut renderer, &images, shown, colour);
        assert_covers(label, damage, &before, &whole);
        support::assert_same_bytes(label, WIDTH, &drawn, &whole);
        assert_within(label, damage, reach);
        before = whole;
    }
    let (damage, drawn, whole) = overlay_frame(&mut renderer, &images, None, Color::WHITE);
    assert!(
        no_damage(damage),
        "a frame that changes nothing reports no damage, not {damage:?}"
    );
    support::assert_same_bytes("still frame", WIDTH, &drawn, &whole);
}

// Frames that keep changing most of the window make a target skip comparing
// for a while, and frames in a row keep skipping. Once the app held still, as
// a TV does between presses of its remote, the next frame summarizes again and
// the one after it draws a part.
#[test]
fn a_pause_ends_the_frames_that_skip_comparing() {
    for keeper in [Keeper::Composition, Keeper::Swapchain(DIRECT)] {
        let Some((_lock, renderer)) = renderer() else {
            return;
        };
        let mut harness = Harness::new(renderer, Scene::MovedThenStill, 1.0, keeper);
        for step in 1..=MOVES {
            harness.frame(step);
        }
        let in_a_row = [MOVES + 1, MOVES + 2].map(|step| harness.frame(step).stats.damage);
        assert_eq!(
            in_a_row,
            [FrameDamage::Skipped; 2],
            "{keeper:?}: frames in a row after the moves keep skipping"
        );
        let schedule = harness.shell.frame_schedule();
        assert!(
            !schedule.needs_frame && !schedule.needs_update,
            "{keeper:?}: the app holds still, {schedule:?}"
        );
        assert_eq!(
            harness.frame(MOVES + 3).stats.damage,
            FrameDamage::Full,
            "{keeper:?}: the frame after the pause summarizes"
        );
        let label = format!("{keeper:?}, the second frame after the pause");
        let after = harness.frame(MOVES + 4).stats;
        assert_within(&label, after.damage, Scene::MovedThenStill.reach());
    }
}

// A surface that keeps its images already shows a frame that changes
// nothing, and the renderer says so before the platform takes an image, so
// such a frame takes none. After a change it draws again, from the scene the
// question collected, the same as the frame drawn whole. The renderer's own
// composition target never claims the surface shows the scene.
#[test]
fn a_surface_that_shows_the_scene_takes_no_frame_until_it_changes() {
    for keeper in [Keeper::Swapchain(DIRECT), Keeper::Composition] {
        let Some((_lock, renderer)) = renderer() else {
            return;
        };
        let mut harness = Harness::new(renderer, Scene::Shape, 1.0, keeper);
        for _ in 0..=SWAPCHAIN_START_FRAMES {
            harness.frame(0);
        }
        let swapchain = keeper != Keeper::Composition;
        harness.update(0);
        let still = harness.shell.renderer().shows_scene(WIDTH, HEIGHT);
        assert_eq!(still, swapchain, "{keeper:?}: a still page");
        harness.update(1);
        let changed = harness.shell.renderer().shows_scene(WIDTH, HEIGHT);
        assert!(!changed, "{keeper:?}: a changed page");
        let frame = harness.draw();
        support::assert_same_bytes(&format!("{keeper:?}"), WIDTH, &frame.kept, &frame.direct);
        harness.update(1);
        let after = harness.shell.renderer().shows_scene(WIDTH, HEIGHT);
        assert_eq!(after, swapchain, "{keeper:?}: the page after the change");
    }
}

// A frame that changes most of the window starts the run of skipped
// comparisons, yet the frame right after it, if it draws the same, as a
// warm-up frame after a page scrolled does, takes no image either.
#[test]
fn a_surface_shows_the_scene_right_after_a_frame_that_moved_the_page() {
    let Some((_lock, renderer)) = renderer() else {
        return;
    };
    let mut harness = Harness::new(renderer, Scene::MovedPage, 1.0, Keeper::Swapchain(DIRECT));
    for _ in 0..=SWAPCHAIN_START_FRAMES {
        harness.frame(0);
    }
    let moved = harness.frame(1).stats.damage;
    assert_eq!(moved, FrameDamage::Full, "the page moved");
    harness.update(1);
    assert!(
        harness.shell.renderer().shows_scene(WIDTH, HEIGHT),
        "the page as it was drawn"
    );
}

// A swapchain of three returning drawables unions damage from prior frames on
// every partial frame; once steady, neither the producer nor the render thread
// allocates another damage buffer.
#[test]
fn a_returning_drawable_over_many_partial_frames_allocates_no_damage_buffers() {
    let Some((_lock, renderer)) = renderer() else {
        return;
    };
    let mut harness = Harness::new(renderer, Scene::WallCursor, 1.0, Keeper::Swapchain(DIRECT));
    let whole = u64::from(WIDTH * HEIGHT);
    for step in 0..24 {
        let frame = harness.frame(step);
        support::assert_same_bytes(&format!("warmup {step}"), WIDTH, &frame.kept, &frame.direct);
    }
    let before = harness.shell.renderer().debug_cpu_allocation_stats();
    for step in 24..72 {
        let frame = harness.frame(step);
        let label = format!("steady {step}: {:?}", frame.stats);
        support::assert_same_bytes(&label, WIDTH, &frame.kept, &frame.direct);
        assert!(
            frame.stats.repainted_pixels < whole,
            "{label}: expected partial repaint"
        );
    }
    let after = harness.shell.renderer().debug_cpu_allocation_stats();
    assert_eq!(
        after.producer_damage_allocations, before.producer_damage_allocations,
        "steady partial frames must not allocate producer damage buffers"
    );
    assert_eq!(
        after.render_damage_allocations, before.render_damage_allocations,
        "steady partial frames must recycle render union buffers without allocating"
    );
}

// An unchanged frame on the threaded present runtime returns both its cull
// region and any displaced producer damage buffer to the producer's pool.
#[test]
fn an_unchanged_threaded_frame_recycles_producer_damage_and_cull_buffers() {
    use cranpose_render_wgpu::{PresentOutcome, PublishOutcome, TestImages};

    let Ok((_lock, mut renderer, target)) =
        crate::present_runtime_contract::threaded_parts(wgpu::TextureFormat::Bgra8UnormSrgb)
    else {
        return;
    };
    let mut runtime = renderer.init_gpu_inline_for_tests(target);
    let ack = renderer
        .present_thread()
        .and_then(|thread| {
            thread.send_attach_offscreen_unacked_for_tests(WIDTH, HEIGHT, TestImages::Kept(3))
        })
        .expect("inline runtime accepts attach control");
    runtime.pump();
    ack.try_recv().expect("test swapchain attached");

    let step_state: Rc<RefCell<Option<MutableState<u32>>>> = Rc::new(RefCell::new(None));
    let slot = Rc::clone(&step_state);
    let mut shell = AppShell::new(
        renderer,
        location_key(file!(), line!(), column!()),
        move || {
            let state = cranpose_core::rememberMutableStateOf(|| 0u32);
            *slot.borrow_mut() = Some(state);
            Page(Scene::Shape, state);
        },
    );
    shell.set_density(1.0);
    shell.set_buffer_size(WIDTH, HEIGHT);
    shell.set_viewport(WIDTH as f32, HEIGHT as f32);
    shell.update();

    let run_frame = |shell: &mut AppShell<WgpuRenderer>,
                     runtime: &mut cranpose_render_wgpu::InlinePresentRuntime,
                     step_val: u32|
     -> PresentOutcome {
        let state = step_state
            .borrow()
            .as_ref()
            .copied()
            .expect("step state initialized");
        shell.debug_enter_app_context(|| state.set(step_val));
        shell.update();
        assert_eq!(
            shell.renderer().publish_frame(WIDTH, HEIGHT),
            PublishOutcome::Published
        );
        runtime.pump();
        let outcomes = crate::present_runtime_contract::drain_outcomes(shell.renderer());
        assert_eq!(outcomes.len(), 1);
        if shell
            .renderer()
            .last_frame_stats()
            .is_some_and(|stats| !stats.pipelines_settled())
        {
            support::wait_for_background_compiler_idle();
        }
        outcomes[0].1
    };

    for step in 0..16 {
        let _warmed = run_frame(&mut shell, &mut runtime, step);
        let _warmed_again = run_frame(&mut shell, &mut runtime, step);
    }
    let before = shell.renderer().debug_cpu_allocation_stats();
    let mut unchanged = 0usize;
    for step in 16..64 {
        let presented = run_frame(&mut shell, &mut runtime, step);
        assert_eq!(
            presented,
            PresentOutcome::Presented,
            "step {step} changed scene and must present"
        );
        let still = run_frame(&mut shell, &mut runtime, step);
        assert_eq!(
            still,
            PresentOutcome::Unchanged,
            "step {step} repeated unchanged must be skipped"
        );
        unchanged += 1;
    }
    assert_eq!(unchanged, 48);
    let after = shell.renderer().debug_cpu_allocation_stats();
    assert_eq!(
        after.producer_damage_allocations, before.producer_damage_allocations,
        "unchanged threaded frames must return producer damage and cull buffers"
    );
    assert_eq!(
        after.render_damage_allocations, before.render_damage_allocations,
        "unchanged threaded frames must not allocate render damage buffers"
    );
    let mut rest = (0..40).map(|_| run_frame(&mut shell, &mut runtime, 63));
    let still = rest.all(|outcome| outcome == PresentOutcome::Unchanged);
    assert!(still, "each frame of a long rest draws nothing");
}

// Checking `shows_scene` ahead of drawing (both when the frame changed and
// when it stayed still) returns displaced producer damage buffers to the
// producer's pool rather than leaking them into the render pool.
#[test]
fn an_early_shows_scene_check_recycles_producer_buffers_across_steady_frames() {
    let Some((_lock, renderer)) = renderer() else {
        return;
    };
    let mut harness = Harness::new(renderer, Scene::Shape, 1.0, Keeper::Swapchain(DIRECT));
    for step in 0..16 {
        harness.update(step);
        let _: bool = harness.shell.renderer().shows_scene(WIDTH, HEIGHT);
        let frame = harness.draw();
        support::assert_same_bytes(&format!("warmup {step}"), WIDTH, &frame.kept, &frame.direct);
        harness.update(step);
        let _: bool = harness.shell.renderer().shows_scene(WIDTH, HEIGHT);
    }
    let before = harness.shell.renderer().debug_cpu_allocation_stats();
    for step in 16..64 {
        harness.update(step);
        assert!(
            !harness.shell.renderer().shows_scene(WIDTH, HEIGHT),
            "step {step}: changed scene must not report shown"
        );
        let frame = harness.draw();
        support::assert_same_bytes(&format!("steady {step}"), WIDTH, &frame.kept, &frame.direct);
        harness.update(step);
        assert!(
            harness.shell.renderer().shows_scene(WIDTH, HEIGHT),
            "step {step}: still scene after draw must report shown"
        );
    }
    let after = harness.shell.renderer().debug_cpu_allocation_stats();
    assert_eq!(
        after.producer_damage_allocations, before.producer_damage_allocations,
        "early shows_scene checks must return displaced producer buffers to the producer pool"
    );
    assert_eq!(
        after.render_damage_allocations, before.render_damage_allocations,
        "early shows_scene checks must not allocate render damage buffers"
    );
}

fn draw_swapchain_step(harness: &mut Harness, step: u32) -> RenderStatsSnapshot {
    harness.update(step);
    let index = harness.presented % SWAPCHAIN_IMAGES;
    let kept = harness.handed_out[index];
    harness.handed_out[index] = true;
    harness.presented += 1;
    let image = &harness.swapchain[index];
    let image_index = u32::try_from(index).expect("swapchain index fits u32");
    let image_count = u32::try_from(SWAPCHAIN_IMAGES).expect("swapchain count fits u32");
    support::draw_settled(harness.shell.renderer(), |renderer| {
        renderer.render_swapchain_image_for_tests(
            &image.texture,
            &image.view,
            image_index,
            image_count,
            kept,
        )
    })
    .expect("swapchain frame renders");
    harness
        .shell
        .renderer()
        .last_frame_stats()
        .expect("frame statistics")
}

// Partial frames presented over a 3-image swapchain while a runtime shader
// stays pending keep stand-in summaries in bounded render-owned slots instead
// of leaking a new buffer on every frame.
#[test]
fn a_pending_shader_across_partial_frames_allocates_no_damage_buffers() {
    const MAX_SHADER_BATCHES: u32 = 6;
    let Some((_lock, renderer)) = support::headless_renderer_parts_compiling_in_background_for(
        wgpu::TextureFormat::Rgba8Unorm,
    )
    .map_err(|err| eprintln!("skipping (headless WGPU init failed): {err}"))
    .ok() else {
        return;
    };
    let mut harness = Harness::new(
        renderer,
        Scene::SlowShaderAndSpot,
        1.0,
        Keeper::Swapchain(DIRECT),
    );
    let whole = u64::from(WIDTH * HEIGHT);
    let encode_step = |batch: u32, frame: u32| batch * SLOW_SHADER_BATCH_STRIDE + frame;

    // Settle the base scene's own pipelines and enter partial-repaint mode
    // across all 3 swapchain images before attaching the slow shaders, so
    // unrelated base-scene landings cannot clear `kept_stand_in_pixels` or
    // turn the test's `Damage::Part` stand-ins into whole-window stand-ins.
    for frame in 0..5 {
        draw_swapchain_step(&mut harness, frame);
    }
    support::wait_for_background_compiler_idle();
    let mut base_stats = draw_swapchain_step(&mut harness, 0);
    for frame in 1..5 {
        base_stats = draw_swapchain_step(&mut harness, frame);
    }
    assert!(
        base_stats.pipelines_settled() && base_stats.repainted_pixels < whole,
        "base scene must settle into partial repaints before slow shaders attach: {base_stats:?}"
    );

    // Fill `FrameDamages` (8 entries) plus one full swapchain rotation with
    // the pending slow shaders active so every image carries `Damage::Part`
    // stand-ins.
    let mut batch = 0u32;
    let mut pending_warmup = 0usize;
    let mut last_stats = draw_swapchain_step(&mut harness, encode_step(batch, 5));
    pending_warmup += usize::from(last_stats.kept_stand_in_pixels > 0);
    for frame in 6..18 {
        if last_stats.kept_stand_in_pixels == 0
            && last_stats.placeholder_draws == 0
            && batch < MAX_SHADER_BATCHES
        {
            batch += 1;
        }
        last_stats = draw_swapchain_step(&mut harness, encode_step(batch, frame));
        pending_warmup += usize::from(last_stats.kept_stand_in_pixels > 0);
    }
    assert!(
        pending_warmup > 0,
        "expected shaders to remain pending across initial swapchain partial frames"
    );
    let mut frame = 18u32;
    if last_stats.kept_stand_in_pixels == 0 && batch < MAX_SHADER_BATCHES {
        if last_stats.placeholder_draws == 0 {
            batch += 1;
        }
        for _ in 0..=SWAPCHAIN_IMAGES {
            draw_swapchain_step(&mut harness, encode_step(batch, frame));
            frame += 1;
        }
    }

    let before = harness.shell.renderer().debug_cpu_allocation_stats();
    let mut pending_steady = 0usize;
    while pending_steady < 12 && frame < 90 {
        let stats = draw_swapchain_step(&mut harness, encode_step(batch, frame));
        frame += 1;
        if stats.kept_stand_in_pixels == 0 {
            if stats.placeholder_draws == 0 && batch < MAX_SHADER_BATCHES {
                batch += 1;
                continue;
            }
            if stats.placeholder_draws > 0 {
                assert!(
                    stats.repainted_pixels < whole,
                    "frame {frame}: expected partial repaint when queueing fresh slow shaders: {stats:?}"
                );
                continue;
            }
            break;
        }
        assert!(
            stats.kept_stand_in_pixels < whole && stats.repainted_pixels < whole,
            "frame {frame}: expected partial stand-ins and partial repaint while shader stays pending: {stats:?}"
        );
        pending_steady += 1;
    }
    assert!(
        pending_steady >= 12,
        "expected at least 12 steady partial frames while shader compiles, got {pending_steady}"
    );
    let after = harness.shell.renderer().debug_cpu_allocation_stats();
    assert_eq!(
        after.producer_damage_allocations, before.producer_damage_allocations,
        "pending-shader partial frames must not allocate producer damage buffers"
    );
    assert_eq!(
        after.render_damage_allocations, before.render_damage_allocations,
        "pending-shader partial frames must recycle render stand-in summary buffers"
    );
    support::wait_for_background_compiler_idle();
}
