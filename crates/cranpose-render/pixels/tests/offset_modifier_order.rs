// Modifiers chained before `Modifier::offset` or `Modifier::offset_with`
// belong to the outer unmoved coordinates, while modifiers chained after them
// move with the offset, matching Jetpack Compose's placement for `background`,
// `draw_behind`, `border`, and `clip_to_bounds`.

use std::{cell::Cell, rc::Rc};

use cranpose_app_shell::AppShell;
use cranpose_core::{MutableState, location_key, rememberMutableStateOf};
use cranpose_render_pixels::PixelsRenderer;
use cranpose_ui::{Box, BoxSpec, Brush, Color, Modifier, Point, Rect, RoundedCornerShape};

const WIDTH: u32 = 120;
const HEIGHT: u32 = 100;

const PAGE: Color = Color::from_rgb_u8(255, 255, 255);
const OUTER_MARK: Color = Color::from_rgb_u8(220, 40, 40);
const INNER_MARK: Color = Color::from_rgb_u8(40, 180, 60);
const BORDER_MARK: Color = Color::from_rgb_u8(30, 80, 230);
const WRAP_MARK: Color = Color::from_rgb_u8(240, 200, 30);
const CHILD_BG: Color = Color::from_rgb_u8(40, 200, 220);

const PAGE_PX: [u8; 4] = [255, 255, 255, 255];
const OUTER_PX: [u8; 4] = [220, 40, 40, 255];
const INNER_PX: [u8; 4] = [40, 180, 60, 255];
const BORDER_PX: [u8; 4] = [30, 80, 230, 255];
const WRAP_PX: [u8; 4] = [240, 200, 30, 255];
const CHILD_BG_PX: [u8; 4] = [40, 200, 220, 255];

const SHIFT: Point = Point::new(20.0, 10.0);

#[derive(Clone, Copy)]
enum OffsetKind {
    Static,
    Lazy,
}

#[derive(Clone, Copy)]
enum Order {
    Before,
    After,
}

#[derive(Clone, Copy)]
enum Effect {
    Background,
    DrawBehind,
    Border,
    Clip,
}

#[derive(Clone, Copy)]
enum ChildKind {
    Full,
    Corner(f32),
    Overflowing,
}

impl ChildKind {
    fn compose(self) {
        match self {
            Self::Full => {
                Box(
                    Modifier::empty().fill_max_size().background(INNER_MARK),
                    BoxSpec::default(),
                    || {},
                );
            }
            Self::Corner(side) => {
                Box(
                    Modifier::empty()
                        .size_points(side, side)
                        .background(INNER_MARK),
                    BoxSpec::default(),
                    || {},
                );
            }
            Self::Overflowing => {
                Box(
                    Modifier::empty().fill_max_size().draw_behind(|scope| {
                        scope.draw_rect_at(
                            Rect {
                                x: -20.0,
                                y: -20.0,
                                width: 80.0,
                                height: 80.0,
                            },
                            Brush::solid(INNER_MARK),
                        );
                    }),
                    BoxSpec::default(),
                    || {},
                );
            }
        }
    }
}

fn render_image(shell: &mut AppShell<PixelsRenderer>) -> Vec<u8> {
    shell.update();
    let mut image = vec![0u8; (WIDTH * HEIGHT * 4) as usize];
    shell
        .primary()
        .with_renderer(|renderer| renderer.draw_scaled(&mut image, WIDTH, HEIGHT, 1.0));
    image
}

fn pixel(image: &[u8], x: u32, y: u32) -> [u8; 4] {
    let index = ((y * WIDTH + x) * 4) as usize;
    image[index..index + 4].try_into().expect("RGBA pixel")
}

fn shell_with_state<T: Copy + PartialEq + 'static>(
    initial: T,
    child: ChildKind,
    build_modifier: impl Fn(MutableState<T>) -> Modifier + 'static,
) -> (AppShell<PixelsRenderer>, MutableState<T>) {
    let slot: Rc<Cell<Option<MutableState<T>>>> = Rc::default();
    let install = Rc::clone(&slot);
    let build_modifier = Rc::new(build_modifier);
    let mut shell = AppShell::new_with_size_and_density(
        PixelsRenderer::new(),
        location_key(file!(), line!(), column!()),
        move || {
            let state = rememberMutableStateOf(|| initial);
            install.set(Some(state));
            let build_modifier = Rc::clone(&build_modifier);
            Box(
                Modifier::empty()
                    .fill_max_size()
                    .background(PAGE)
                    .padding(20.0),
                BoxSpec::default(),
                move || {
                    Box(build_modifier(state), BoxSpec::default(), move || {
                        child.compose();
                    });
                },
            );
        },
        (WIDTH, HEIGHT),
        (WIDTH as f32, HEIGHT as f32),
        1.0,
    );
    shell.update();
    (shell, slot.get().expect("state installed"))
}

fn apply_effect(modifier: Modifier, effect: Effect) -> Modifier {
    match effect {
        Effect::Background => modifier.background(OUTER_MARK),
        Effect::DrawBehind => modifier.draw_behind(|scope| {
            scope.draw_rect(Brush::solid(OUTER_MARK));
        }),
        Effect::Border => modifier.border(4.0, BORDER_MARK, RoundedCornerShape::uniform(0.0)),
        Effect::Clip => modifier.clip_to_bounds(),
    }
}

fn apply_offset(modifier: Modifier, kind: OffsetKind, shift: MutableState<Point>) -> Modifier {
    match kind {
        OffsetKind::Static => {
            let point = shift.get();
            modifier.offset(point.x, point.y)
        }
        OffsetKind::Lazy => modifier.offset_with(move || shift.get()),
    }
}

fn shifted_frame(kind: OffsetKind, order: Order, effect: Effect, child: ChildKind) -> Vec<u8> {
    let (mut shell, shift) = shell_with_state(Point::default(), child, move |state| {
        let base = Modifier::empty().size_points(40.0, 40.0);
        match order {
            Order::Before => apply_offset(apply_effect(base, effect), kind, state),
            Order::After => apply_effect(apply_offset(base, kind, state), effect),
        }
    });
    drop(render_image(&mut shell));
    shift.set(SHIFT);
    render_image(&mut shell)
}

fn assert_background_or_draw_behind(kind: OffsetKind, effect: Effect) {
    let before = shifted_frame(kind, Order::Before, effect, ChildKind::Full);
    assert_eq!(
        pixel(&before, 10, 10),
        PAGE_PX,
        "background page stays white"
    );
    assert_eq!(
        pixel(&before, 25, 25),
        OUTER_PX,
        "modifier before offset stays at outer (20..60, 20..60)"
    );
    assert_eq!(
        pixel(&before, 45, 35),
        INNER_PX,
        "overlap shows offset child over outer draw"
    );
    assert_eq!(
        pixel(&before, 70, 50),
        INNER_PX,
        "shifted region shows offset child"
    );

    let after = shifted_frame(kind, Order::After, effect, ChildKind::Corner(16.0));
    assert_eq!(
        pixel(&after, 25, 25),
        PAGE_PX,
        "modifier after offset leaves outer unmoved area empty"
    );
    assert_eq!(
        pixel(&after, 45, 35),
        INNER_PX,
        "corner child moves with offset"
    );
    assert_eq!(
        pixel(&after, 70, 55),
        OUTER_PX,
        "modifier after offset moves to (40..80, 30..70)"
    );
}

#[test]
fn background_before_and_after_offset_and_offset_with_matches_compose() {
    assert_background_or_draw_behind(OffsetKind::Static, Effect::Background);
    assert_background_or_draw_behind(OffsetKind::Lazy, Effect::Background);
}

#[test]
fn draw_behind_before_and_after_offset_and_offset_with_matches_compose() {
    assert_background_or_draw_behind(OffsetKind::Static, Effect::DrawBehind);
    assert_background_or_draw_behind(OffsetKind::Lazy, Effect::DrawBehind);
}

fn assert_border(kind: OffsetKind) {
    let before = shifted_frame(kind, Order::Before, Effect::Border, ChildKind::Full);
    assert_eq!(
        pixel(&before, 22, 22),
        BORDER_PX,
        "outer top-left border stays unmoved"
    );
    assert_eq!(
        pixel(&before, 58, 45),
        BORDER_PX,
        "outer right border draws over the offset child at x=56..60"
    );
    assert_eq!(
        pixel(&before, 50, 45),
        INNER_PX,
        "interior inside outer border shows child"
    );
    assert_eq!(
        pixel(&before, 78, 50),
        INNER_PX,
        "moved child right edge carries no border"
    );

    let after = shifted_frame(kind, Order::After, Effect::Border, ChildKind::Full);
    assert_eq!(
        pixel(&after, 22, 22),
        PAGE_PX,
        "outer unmoved area has no border"
    );
    assert_eq!(pixel(&after, 42, 32), BORDER_PX, "border moves with offset");
    assert_eq!(
        pixel(&after, 78, 50),
        BORDER_PX,
        "moved right border draws over child"
    );
    assert_eq!(
        pixel(&after, 55, 45),
        INNER_PX,
        "interior inside moved border shows child"
    );
}

#[test]
fn border_before_and_after_offset_and_offset_with_matches_compose() {
    assert_border(OffsetKind::Static);
    assert_border(OffsetKind::Lazy);
}

fn assert_clip(kind: OffsetKind) {
    let before = shifted_frame(kind, Order::Before, Effect::Clip, ChildKind::Full);
    assert_eq!(
        pixel(&before, 25, 25),
        PAGE_PX,
        "unmoved top-left gap stays empty"
    );
    assert_eq!(
        pixel(&before, 50, 45),
        INNER_PX,
        "overlap inside outer clip shows child"
    );
    assert_eq!(
        pixel(&before, 70, 45),
        PAGE_PX,
        "child past outer clip right edge is clipped"
    );
    assert_eq!(
        pixel(&before, 50, 65),
        PAGE_PX,
        "child past outer clip bottom edge is clipped"
    );

    let after = shifted_frame(kind, Order::After, Effect::Clip, ChildKind::Overflowing);
    assert_eq!(
        pixel(&after, 30, 40),
        PAGE_PX,
        "overflow left of moved clip is clipped even inside unmoved bounds"
    );
    assert_eq!(
        pixel(&after, 50, 45),
        INNER_PX,
        "interior of moved clip shows child"
    );
    assert_eq!(
        pixel(&after, 70, 55),
        INNER_PX,
        "content inside moved clip (40..80, 30..70) is not clipped at outer x=60"
    );
    assert_eq!(
        pixel(&after, 85, 55),
        PAGE_PX,
        "overflow right of moved clip is clipped"
    );
}

#[test]
fn clip_before_and_after_offset_and_offset_with_matches_compose() {
    assert_clip(OffsetKind::Static);
    assert_clip(OffsetKind::Lazy);
}

#[test]
fn clip_then_draw_behind_then_offset_with_keeps_clip_and_draw_unmoved() {
    let (mut shell, travel) = shell_with_state(0.0f32, ChildKind::Full, |travel| {
        Modifier::empty()
            .size_points(40.0, 40.0)
            .clip_to_bounds()
            .draw_behind(move |scope| {
                // Mirrors LiquidPullToRefreshBox: paints in the top gap of the unmoved box.
                let height = travel.get();
                if height > 0.0 {
                    scope.draw_rect_at(
                        Rect {
                            x: 0.0,
                            y: 0.0,
                            width: scope.size().width,
                            height,
                        },
                        Brush::solid(OUTER_MARK),
                    );
                }
            })
            .offset_with(move || Point::new(0.0, travel.get()))
    });

    let rest = render_image(&mut shell);
    assert_eq!(
        pixel(&rest, 35, 30),
        INNER_PX,
        "resting child fills top of box"
    );
    assert_eq!(
        pixel(&rest, 35, 70),
        PAGE_PX,
        "below resting box stays white"
    );

    travel.set(20.0);
    let pulled = render_image(&mut shell);
    assert_eq!(
        pixel(&pulled, 35, 30),
        OUTER_PX,
        "draw_behind stays in the top gap (20..40) instead of moving down with offset_with"
    );
    assert_eq!(
        pixel(&pulled, 35, 50),
        INNER_PX,
        "offset child occupies the lower half (40..60) inside the outer clip"
    );
    assert_eq!(
        pixel(&pulled, 35, 70),
        PAGE_PX,
        "offset child past y=60 is clipped by the outer clip_to_bounds"
    );
}

#[test]
fn clip_then_background_and_border_before_offset_with_keep_layered_order() {
    let (mut shell, shift) = shell_with_state(Point::default(), ChildKind::Corner(12.0), |shift| {
        Modifier::empty()
            .size_points(40.0, 40.0)
            .background(WRAP_MARK)
            .padding(4.0)
            .clip_to_bounds()
            .background(OUTER_MARK)
            .border(4.0, BORDER_MARK, RoundedCornerShape::uniform(0.0))
            .offset_with(move || shift.get())
            .background(CHILD_BG)
    });
    drop(render_image(&mut shell));
    shift.set(Point::new(12.0, 8.0));
    let frame = render_image(&mut shell);

    assert_eq!(pixel(&frame, 10, 10), PAGE_PX, "outside box stays white");
    assert_eq!(
        pixel(&frame, 22, 22),
        WRAP_PX,
        "outermost background before padding and clip fills the unpadded rim (20..24)"
    );
    assert_eq!(
        pixel(&frame, 26, 26),
        BORDER_PX,
        "border inside padding before offset_with stays on the padded edge (24..28)"
    );
    assert_eq!(
        pixel(&frame, 30, 30),
        OUTER_PX,
        "background inside clip before offset_with covers unmoved padded interior"
    );
    assert_eq!(
        pixel(&frame, 40, 36),
        INNER_PX,
        "child moves to (24+12..24+24, 24+8..24+20) = (36..48, 32..44)"
    );
    assert_eq!(
        pixel(&frame, 50, 48),
        CHILD_BG_PX,
        "background after offset_with moves inside the padded clip (36..56, 32..56)"
    );
    assert_eq!(
        pixel(&frame, 54, 48),
        BORDER_PX,
        "border before offset_with draws over the moved content at padded right edge x=52..56"
    );
    assert_eq!(
        pixel(&frame, 58, 48),
        WRAP_PX,
        "moved content past padded clip right edge x=56 is clipped, revealing outer WRAP_MARK rim"
    );
    assert_eq!(
        pixel(&frame, 64, 48),
        PAGE_PX,
        "moved content past outer box right edge x=60 is clipped"
    );
}
