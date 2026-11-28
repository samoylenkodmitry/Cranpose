use std::{cell::RefCell, rc::Rc};

use cranpose_app_shell::AppShell;
use cranpose_core::{MutableState, location_key};
use cranpose_render_wgpu::{CapturedFrame, RenderStatsSnapshot, WgpuRenderer};
use cranpose_ui::{
    Alignment, Box, BoxSpec, Brush, Canvas, Color, CompositingStrategy, DrawStyle, GraphicsLayer,
    Modifier, Path, Point, Stroke, Text, TextStyle, composable,
    text::{SpanStyle, TextUnit},
};

use crate::support;

const WIDTH: u32 = 240;
const HEIGHT: u32 = 120;
const HALF: usize = (WIDTH / 2) as usize;
const PAGE: Color = Color(1.0, 1.0, 1.0, 1.0);

/// One of the two cards: where it sits, how it is scaled and turned, and its
/// colour. The cards' scales differ, so their surfaces rasterize at scales of
/// their own.
struct Card {
    x: f32,
    scale: f32,
    degrees: f32,
    color: Color,
}

const CARDS: [Card; 2] = [
    Card {
        x: 20.0,
        scale: 0.9,
        degrees: 20.0,
        color: Color(0.85, 0.25, 0.30, 1.0),
    },
    Card {
        x: 140.0,
        scale: 0.7,
        degrees: -35.0,
        color: Color(0.20, 0.55, 0.85, 1.0),
    },
];

#[composable]
fn Cards(shown: [bool; 2], label: MutableState<u32>) {
    Box(
        Modifier::empty()
            .size_points(WIDTH as f32, HEIGHT as f32)
            .background(PAGE),
        BoxSpec::default(),
        move || {
            for card in CARDS
                .iter()
                .zip(shown)
                .filter_map(|(card, shown)| shown.then_some(card))
            {
                let (scale, degrees, color) = (card.scale, card.degrees, card.color);
                Box(
                    Modifier::empty()
                        .offset(card.x, 20.0)
                        .size_points(80.0, 80.0)
                        .graphics_layer_value(GraphicsLayer {
                            scale_x: scale,
                            scale_y: scale,
                            rotation_z: degrees,
                            compositing_strategy: CompositingStrategy::Offscreen,
                            ..Default::default()
                        })
                        .background(color)
                        .rounded_corners(10.0),
                    BoxSpec::new().content_alignment(Alignment::CENTER),
                    move || {
                        Text(
                            format!("card {}", label.get()),
                            Modifier::empty(),
                            TextStyle::from_span_style(SpanStyle {
                                color: Some(Color::WHITE),
                                font_size: TextUnit::Sp(16.0),
                                ..Default::default()
                            }),
                        );
                    },
                );
            }
        },
    );
}

struct CardsHarness {
    shell: AppShell<WgpuRenderer>,
    label: Rc<RefCell<Option<MutableState<u32>>>>,
}

impl CardsHarness {
    fn new(renderer: WgpuRenderer, shown: [bool; 2]) -> Self {
        let root_key = location_key(file!(), line!(), column!());
        let label: Rc<RefCell<Option<MutableState<u32>>>> = Rc::new(RefCell::new(None));
        let label_for_app = Rc::clone(&label);
        let mut shell = AppShell::new(renderer, root_key, move || {
            let state = cranpose_core::rememberMutableStateOf(|| 0u32);
            *label_for_app.borrow_mut() = Some(state);
            Cards(shown, state);
        });
        shell.set_viewport(WIDTH as f32, HEIGHT as f32);
        shell.set_buffer_size(WIDTH, HEIGHT);
        shell.update();
        Self { shell, label }
    }

    /// Settles the cards' pipelines, then relabels them so the measured
    /// frame renders their surfaces afresh.
    fn relabeled_frame(&mut self) -> (RenderStatsSnapshot, CapturedFrame) {
        support::settle(|| support::update_and_capture(&mut self.shell, WIDTH, HEIGHT));
        support::wait_for_background_compiler_idle();
        let label = self
            .label
            .borrow()
            .as_ref()
            .copied()
            .expect("label captured");
        self.shell.debug_enter_app_context(|| label.set(1));
        support::update_and_capture(&mut self.shell, WIDTH, HEIGHT)
    }
}

fn half(frame: &CapturedFrame, right: bool) -> Vec<u8> {
    let row_bytes = WIDTH as usize * 4;
    let start = if right { HALF * 4 } else { 0 };
    frame
        .pixels
        .chunks_exact(row_bytes)
        .flat_map(|row| row[start..start + HALF * 4].iter().copied())
        .collect()
}

#[test]
fn surfaces_at_different_scales_share_one_atlas_pass_and_draw_as_they_do_alone() {
    let Ok((_lock, renderer)) = support::headless_renderer_parts() else {
        eprintln!("skipping (headless WGPU init failed)");
        return;
    };
    let (both_stats, both) = CardsHarness::new(renderer, [true, true]).relabeled_frame();
    let alone = |shown| {
        CardsHarness::new(
            support::headless_renderer_beside_locked().expect("reference renderer"),
            shown,
        )
        .relabeled_frame()
    };
    let (left_stats, left) = alone([true, false]);
    let (_, right) = alone([false, true]);
    assert!(
        both_stats.pipelines_settled(),
        "the measured frame drew with stand-in pipelines: {both_stats:?}"
    );
    assert_eq!(both_stats.isolated_layer_renders, 2);
    assert_eq!(left_stats.isolated_layer_renders, 1);
    assert_eq!(
        both_stats.pass_count, left_stats.pass_count,
        "two surfaces at scales of their own render in one atlas pass, no more passes \
         than one surface alone"
    );
    support::assert_same_bytes(
        "left card",
        WIDTH / 2,
        &half(&left, false),
        &half(&both, false),
    );
    support::assert_same_bytes(
        "right card",
        WIDTH / 2,
        &half(&right, true),
        &half(&both, true),
    );
}

/// Tiles each composited through a surface of its own, `side` points square.
/// The odd tiles take a shade of blue from `phase`.
#[composable]
fn Tiles(side: MutableState<f32>, phase: MutableState<u32>) {
    Box(
        Modifier::empty()
            .size_points(WIDTH as f32, HEIGHT as f32)
            .background(PAGE),
        BoxSpec::default(),
        move || {
            for index in 0..6u8 {
                let side = side.get();
                let shade = if index % 2 == 1 { phase.get() % 8 } else { 0 };
                Box(
                    Modifier::empty()
                        .offset(8.0 + f32::from(index) * 38.0, 20.0)
                        .size_points(side, side)
                        .graphics_layer_value(GraphicsLayer {
                            compositing_strategy: CompositingStrategy::Offscreen,
                            ..Default::default()
                        })
                        .background(Color(
                            0.15 * f32::from(index),
                            0.4,
                            0.8 - 0.05 * shade as f32,
                            1.0,
                        ))
                        .rounded_corners(6.0),
                    BoxSpec::default(),
                    || {},
                );
            }
        },
    );
}

/// The tiles' side and the odd tiles' phase.
type TileStates = (MutableState<f32>, MutableState<u32>);

fn tiles_shell(
    renderer: WgpuRenderer,
    side: f32,
    density: u32,
) -> (AppShell<WgpuRenderer>, TileStates) {
    let state: Rc<RefCell<Option<TileStates>>> = Rc::new(RefCell::new(None));
    let state_for_app = Rc::clone(&state);
    let mut shell = AppShell::new_with_size_and_density(
        renderer,
        location_key(file!(), line!(), column!()),
        move || {
            let side = cranpose_core::rememberMutableStateOf(|| side);
            let phase = cranpose_core::rememberMutableStateOf(|| 0u32);
            *state_for_app.borrow_mut() = Some((side, phase));
            Tiles(side, phase);
        },
        (WIDTH * density, HEIGHT * density),
        (WIDTH as f32, HEIGHT as f32),
        density as f32,
    );
    shell.update();
    let states = state
        .borrow()
        .as_ref()
        .copied()
        .expect("tile states captured");
    (shell, states)
}

/// Resizes the still tiles twice, checks the second resize draws what a
/// fresh renderer draws and returns the new textures each resize took;
/// none when there is no GPU. The tiles' kept atlas stays until the frame
/// that replaces them ends, so the first resize may take one texture beside
/// it; the second finds that atlas back in the pool.
fn resize_tiles_twice(first: f32, second: f32) -> Option<(u32, u32)> {
    let Ok((_lock, renderer)) = support::headless_renderer_parts() else {
        eprintln!("skipping (headless WGPU init failed)");
        return None;
    };
    let (mut shell, (side, _)) = tiles_shell(renderer, 36.0, 1);
    support::settle(|| support::update_and_capture(&mut shell, WIDTH, HEIGHT));
    support::wait_for_background_compiler_idle();
    shell.debug_enter_app_context(|| side.set(first));
    let (stats, _) = support::update_and_capture(&mut shell, WIDTH, HEIGHT);
    assert_eq!(stats.isolated_layer_renders, 6);
    let first_news = stats.offscreen_news;
    shell.debug_enter_app_context(|| side.set(second));
    let (stats, resized) = support::update_and_capture(&mut shell, WIDTH, HEIGHT);
    assert_eq!(stats.isolated_layer_renders, 6);
    let reference = {
        let (mut fresh, _) = tiles_shell(
            support::headless_renderer_beside_locked().expect("reference renderer"),
            second,
            1,
        );
        support::settle(|| support::update_and_capture(&mut fresh, WIDTH, HEIGHT))
    };
    support::assert_same_bytes("resized tiles", WIDTH, &reference.pixels, &resized.pixels);
    Some((first_news, stats.offscreen_news))
}

#[test]
fn an_atlas_whose_surfaces_shrink_to_a_third_draws_into_the_texture_it_had() {
    let Some((first, second)) = resize_tiles_twice(20.0, 19.0) else {
        return;
    };
    assert!(
        first <= 1,
        "the smaller atlas takes one texture beside the kept one, not {first}"
    );
    assert_eq!(
        second, 0,
        "the next atlas takes the texture the larger one drew into"
    );
}

#[test]
fn an_atlas_whose_surfaces_grow_a_little_takes_one_texture_at_most() {
    let Some((first, second)) = resize_tiles_twice(40.0, 41.0) else {
        return;
    };
    assert!(
        first <= 1,
        "the grown atlas takes one texture beside the kept one, not {first}"
    );
    assert!(
        second <= 1,
        "a step of growth takes one texture of its own size on Metal and none \
         where new atlases take a step of headroom, not {second}"
    );
}

/// Tiles that hold still are kept and drawn from the cache as a fresh
/// renderer draws them. A copy-free renderer keeps them where their atlas
/// drew them, at no copy; another copies each out of the shared atlas.
#[test]
fn kept_atlas_surfaces_are_read_in_place_without_copies() {
    let Ok((_lock, renderer)) = support::headless_renderer_parts() else {
        eprintln!("skipping (headless WGPU init failed)");
        return;
    };
    let (mut shell, _) = tiles_shell(renderer, 36.0, 1);
    let (mut copies, mut hits) = (0, 0);
    let mut frame = || {
        let (stats, captured) = support::update_and_capture(&mut shell, WIDTH, HEIGHT);
        copies += stats.copy_count;
        hits += stats.layer_cache_hits;
        (stats, captured)
    };
    support::settle(&mut frame);
    support::wait_for_background_compiler_idle();
    frame();
    let (_, kept) = frame();
    assert!(
        hits > 0,
        "the still tiles are kept and drawn from the cache"
    );
    if support::renders_copy_free() {
        assert_eq!(
            copies, 0,
            "kept surfaces stay in the atlas they were drawn in"
        );
    } else {
        assert!(copies > 0, "kept surfaces are copied out of the atlas");
    }

    let (mut fresh, _) = tiles_shell(
        support::headless_renderer_beside_locked().expect("reference renderer"),
        36.0,
        1,
    );
    let reference = support::settle(|| support::update_and_capture(&mut fresh, WIDTH, HEIGHT));
    support::assert_same_bytes("kept tiles", WIDTH, &reference.pixels, &kept.pixels);
}

/// The odd tiles change every frame from the third on, as a starting
/// screen's animations do: a renderer that copies kept surfaces out of the
/// shared atlas copies none of them out, since the second frame repeated
/// the first, and keeps the still tiles once they held still for two frames
/// after their first.
#[test]
fn a_starting_screens_animated_atlas_members_take_no_copies() {
    const FRAMES: u32 = 8;
    let Ok((_lock, renderer)) = support::headless_renderer_parts_copying_uploads() else {
        eprintln!("skipping (headless WGPU init failed)");
        return;
    };
    let (mut shell, (_, phase)) = tiles_shell(renderer, 30.0, 1);
    let mut copies = Vec::new();
    let mut last = None;
    for frame in 0..FRAMES {
        if frame >= 2 {
            shell.debug_enter_app_context(|| phase.set(frame));
        }
        let (stats, _) = support::update_and_capture(&mut shell, WIDTH, HEIGHT);
        assert!(
            stats.pipelines_settled(),
            "frame {frame} drew with stand-in pipelines: {stats:?}"
        );
        copies.push(stats.copy_count);
        last = Some(stats);
    }
    assert_eq!(
        copies,
        [0, 0, 3, 0, 0, 0, 0, 0],
        "the three still tiles are copied out once, on their third frame"
    );
    let last = last.expect("frames rendered");
    assert_eq!(
        last.layer_cache_hits, 3,
        "the still tiles draw from the cache"
    );
    assert_eq!(last.isolated_layer_renders, 3, "the changing tiles render");
}

/// A host that builds its shell at a density and sets nothing more, as a
/// headless bench or an embedder does, gets surfaces rasterized at that
/// density, as on a device: the first tile, 30 points wide from x = 8, ends
/// at device pixel 114 with the gap to the next tile after it, and each
/// surface holds at least the tile's 90 by 90 device pixels.
#[test]
fn a_shell_built_at_a_density_rasterizes_its_surfaces_at_that_density() {
    const DENSITY: u32 = 3;
    let Ok((_lock, renderer)) = support::headless_renderer_parts() else {
        eprintln!("skipping (headless WGPU init failed)");
        return;
    };
    let (width, height) = (WIDTH * DENSITY, HEIGHT * DENSITY);
    let (mut shell, (side, _)) = tiles_shell(renderer, 36.0, DENSITY);
    support::settle(|| support::update_and_capture(&mut shell, width, height));
    support::wait_for_background_compiler_idle();
    shell.debug_enter_app_context(|| side.set(30.0));
    let (stats, frame) = support::update_and_capture(&mut shell, width, height);
    assert_eq!(stats.isolated_layer_renders, 6);
    let side_px = u64::from(30 * DENSITY);
    assert!(
        stats.isolated_layer_pixels >= 6 * side_px * side_px,
        "six surfaces of {side_px} by {side_px} device pixels: {stats:?}"
    );
    let pixel = |x: u32, y: u32| {
        let at = ((y * width + x) * 4) as usize;
        &frame.pixels[at..at + 4]
    };
    let middle = (20 + 15) * DENSITY;
    let page = pixel(2, 2);
    assert_ne!(
        pixel(112, middle),
        page,
        "the first tile reaches device pixel 114"
    );
    assert_eq!(
        pixel(116, middle),
        page,
        "the gap after the first tile starts at device pixel 114"
    );
}

/// How many cards draw on each frame of [`changing_cards_shell`]'s cycle:
/// rows of five scrolling through a list change one row or two a frame.
const CHANGING_COUNTS: [u32; 7] = [5, 10, 10, 10, 5, 5, 10];
/// Every this many frames, four small avatars draw instead of the cards:
/// further apart than a texture stays pooled unused.
const AVATAR_FRAMES: u32 = 150;
/// The frames a card's width holds before it steps, as a list whose width
/// follows the frame measures its cards a point wider or narrower.
const WIDTH_STEP_FRAMES: u32 = 20;
const WIDTH_STEPS: u32 = 6;
const CARDS_WIDTH: u32 = 330;
const CARDS_HEIGHT: u32 = 176;
const CARDS_DENSITY: u32 = 3;

/// `count` cards composited through surfaces of their own, each a colour
/// that follows `frame`, so every card draws again on every frame, and a
/// point wider each [`WIDTH_STEP_FRAMES`] frames up to [`WIDTH_STEPS`]
/// points, then narrow again; four avatars of their own instead every
/// [`AVATAR_FRAMES`] frames.
#[composable]
fn ChangingCards(count: MutableState<u32>, frame: MutableState<u32>) {
    Box(
        Modifier::empty()
            .size_points(CARDS_WIDTH as f32, CARDS_HEIGHT as f32)
            .background(PAGE),
        BoxSpec::default(),
        move || {
            let frame = frame.get();
            let width = 58.0 + ((frame / WIDTH_STEP_FRAMES) % WIDTH_STEPS) as f32;
            let count = count.get();
            let (count, width, height) = if frame.is_multiple_of(AVATAR_FRAMES) {
                (4, 16.0, 16.0)
            } else {
                (count, width, 83.0)
            };
            for index in 0..count {
                let shade = ((frame + index) % 8) as f32 / 8.0;
                Box(
                    Modifier::empty()
                        .offset(
                            2.0 + (index % 5) as f32 * 65.0,
                            4.0 + (index / 5) as f32 * 86.0,
                        )
                        .size_points(width, height)
                        .graphics_layer_value(GraphicsLayer {
                            compositing_strategy: CompositingStrategy::Offscreen,
                            ..Default::default()
                        })
                        .background(Color(shade, 0.4, 0.8, 1.0))
                        .rounded_corners(6.0),
                    BoxSpec::default(),
                    || {},
                );
            }
        },
    );
}

/// The number of cards drawn and the frame they follow.
type CardStates = (MutableState<u32>, MutableState<u32>);

fn changing_cards_shell(
    renderer: WgpuRenderer,
) -> (AppShell<WgpuRenderer>, MutableState<u32>, MutableState<u32>) {
    let states: Rc<RefCell<Option<CardStates>>> = Rc::new(RefCell::new(None));
    let states_for_app = Rc::clone(&states);
    let mut shell = AppShell::new_with_size_and_density(
        renderer,
        location_key(file!(), line!(), column!()),
        move || {
            let count = cranpose_core::rememberMutableStateOf(|| CHANGING_COUNTS[0]);
            let frame = cranpose_core::rememberMutableStateOf(|| 0u32);
            *states_for_app.borrow_mut() = Some((count, frame));
            ChangingCards(count, frame);
        },
        (CARDS_WIDTH * CARDS_DENSITY, CARDS_HEIGHT * CARDS_DENSITY),
        (CARDS_WIDTH as f32, CARDS_HEIGHT as f32),
        CARDS_DENSITY as f32,
    );
    shell.update();
    let (count, frame) = states.borrow().as_ref().copied().expect("states captured");
    (shell, count, frame)
}

/// Frames that draw a varying number of surfaces again keep drawing them into
/// the atlas texture the busiest of them needed, the avatars' frames too:
/// none takes a texture of its own once those numbers have been seen,
/// however long the cycle runs, and the textures held weigh no more than
/// the first cycle's did. The last frame draws what a fresh renderer draws.
/// The frame after the avatars' is left out: its cards are new layers again,
/// and the layer cache may keep one of them at once.
#[test]
fn surfaces_drawn_again_in_varying_numbers_take_no_new_atlas_textures() {
    let Ok((_lock, renderer)) = support::headless_renderer_parts() else {
        eprintln!("skipping (headless WGPU init failed)");
        return;
    };
    let (width, height) = (CARDS_WIDTH * CARDS_DENSITY, CARDS_HEIGHT * CARDS_DENSITY);
    let (mut shell, count, frame) = changing_cards_shell(renderer);
    let step = |shell: &mut AppShell<WgpuRenderer>, index: u32| {
        shell.debug_enter_app_context(|| {
            count.set(CHANGING_COUNTS[index as usize % CHANGING_COUNTS.len()]);
            frame.set(index);
        });
        support::update_and_capture(shell, width, height)
    };
    let mut index = 0;
    support::settle(|| {
        index += 1;
        step(&mut shell, index)
    });
    support::wait_for_background_compiler_idle();
    let mut first_cycle_bytes = 0;
    for _ in 0..AVATAR_FRAMES {
        index += 1;
        let (stats, _) = step(&mut shell, index);
        first_cycle_bytes = first_cycle_bytes.max(stats.offscreen_pool_bytes);
    }
    let (mut news, mut heavier) = (Vec::new(), Vec::new());
    for _ in 0..3 * AVATAR_FRAMES {
        index += 1;
        let (stats, _) = step(&mut shell, index);
        let allowed = if index % AVATAR_FRAMES == 1 {
            u32::MAX
        } else {
            0
        };
        if stats.offscreen_news > allowed {
            news.push((index, stats.offscreen_news));
        }
        if stats.offscreen_pool_bytes > first_cycle_bytes {
            heavier.push((index, stats.offscreen_pool_bytes));
        }
    }
    assert!(news.is_empty(), "frames that took new textures: {news:?}");
    assert!(
        heavier.is_empty(),
        "frames that held more than the first cycle's {first_cycle_bytes} bytes: {heavier:?}"
    );

    let (_, drawn) = support::update_and_capture(&mut shell, width, height);
    let (mut fresh, fresh_count, fresh_frame) = changing_cards_shell(
        support::headless_renderer_beside_locked().expect("reference renderer"),
    );
    fresh.debug_enter_app_context(|| {
        fresh_count.set(CHANGING_COUNTS[index as usize % CHANGING_COUNTS.len()]);
        fresh_frame.set(index);
    });
    let reference = support::settle(|| support::update_and_capture(&mut fresh, width, height));
    support::assert_same_bytes("changing cards", width, &reference.pixels, &drawn.pixels);
}

/// Frames that draw two cards again after frames that drew ten keep the ten
/// cards' atlas texture for a while, taking no texture of their own, then
/// shrink it once to about the two cards' size: a render pass clears and
/// stores its whole attachment, so the ten cards' atlas would cost five
/// times the pixels the two need. The atlas's pixels are what a frame draws
/// beyond the same frame without the cards. The last frame draws what a
/// fresh renderer draws.
#[test]
fn an_atlas_whose_surfaces_stay_fewer_keeps_its_texture_a_while_then_shrinks_once() {
    const BUSY_FRAMES: u32 = 20;
    const HELD_FRAMES: usize = 60;
    const MOST_FRAMES: usize = 1_000;
    let Ok((_lock, renderer)) = support::headless_renderer_parts() else {
        eprintln!("skipping (headless WGPU init failed)");
        return;
    };
    let (width, height) = (CARDS_WIDTH * CARDS_DENSITY, CARDS_HEIGHT * CARDS_DENSITY);
    let (mut shell, count, frame) = changing_cards_shell(renderer);
    let step = |shell: &mut AppShell<WgpuRenderer>, cards: u32, index: &mut u32| {
        *index += 1;
        if index.is_multiple_of(AVATAR_FRAMES) {
            *index += 1;
        }
        let at = *index;
        shell.debug_enter_app_context(|| {
            count.set(cards);
            frame.set(at);
        });
        support::update_and_capture(shell, width, height)
    };
    let mut index = 0;
    support::settle(|| step(&mut shell, 10, &mut index));
    support::wait_for_background_compiler_idle();
    for _ in 0..BUSY_FRAMES {
        step(&mut shell, 10, &mut index);
    }
    let mut quiet = Vec::new();
    let mut drawn = None;
    for _ in 0..MOST_FRAMES {
        let (stats, _) = step(&mut shell, 2, &mut index);
        assert_eq!(stats.isolated_layer_renders, 2, "{stats:?}");
        quiet.push((stats.offscreen_news, stats.pass_pixels));
        if quiet.len() > HELD_FRAMES && stats.offscreen_news > 0 {
            let (stats, captured) = step(&mut shell, 2, &mut index);
            quiet.push((stats.offscreen_news, stats.pass_pixels));
            drawn = Some((stats, captured, index));
            break;
        }
    }
    let held = &quiet[..HELD_FRAMES];
    assert!(
        held.iter()
            .all(|&(news, pixels)| news == 0 && pixels == held[0].1),
        "the two cards' first frames keep the texture they had: {held:?}"
    );
    let news: u32 = quiet.iter().map(|&(news, _)| news).sum();
    assert_eq!(
        news, 1,
        "the texture shrinks once within {MOST_FRAMES} frames"
    );
    let (stats, drawn, drawn_at) = drawn.expect("the texture shrank");
    let (without_cards, _) = step(&mut shell, 0, &mut index);
    assert_eq!(
        without_cards.isolated_layer_renders, 0,
        "the frame without cards renders no surface"
    );
    assert_eq!(
        without_cards.pass_count + 1,
        stats.pass_count,
        "the frame without cards draws all but the atlas"
    );
    let atlas_pixels = stats.pass_pixels - without_cards.pass_pixels;
    assert!(
        2 * atlas_pixels <= 3 * stats.isolated_layer_pixels,
        "the shrunk atlas holds {atlas_pixels} pixels for {} of surfaces",
        stats.isolated_layer_pixels
    );
    assert!(
        stats.pass_pixels < held[0].1,
        "the shrunk atlas draws fewer pixels than the ten cards' did"
    );

    let (mut fresh, fresh_count, fresh_frame) = changing_cards_shell(
        support::headless_renderer_beside_locked().expect("reference renderer"),
    );
    fresh.debug_enter_app_context(|| {
        fresh_count.set(2);
        fresh_frame.set(drawn_at);
    });
    let reference = support::settle(|| support::update_and_capture(&mut fresh, width, height));
    support::assert_same_bytes("two cards", width, &reference.pixels, &drawn.pixels);
}

const BOUNDARY_WIDTH: u32 = 650;
const BOUNDARY_HEIGHT: u32 = 350;
const BOUNDARY_DENSITY: u32 = 2;

fn draw_boundary_card(scope: &mut dyn cranpose_ui::DrawScope, index: u32, frame: u32) {
    let s = BOUNDARY_DENSITY as f32;
    let strip_x = (index % 2) as f32 * 300.0;
    let mut area = Path::new();
    let mut stroke = Path::new();
    area.move_to(Point::new(strip_x, 120.0));
    for i in 0..=20usize {
        let t = i as f32 / 20.0;
        let phase = (frame as f32 * 0.37) + (index as f32 * 1.13) + t * 11.7;
        let p = Point::new(
            strip_x + t * 90.0,
            120.0 * (0.88 - 0.76 * (0.5 + 0.5 * phase.sin())),
        );
        area.line_to(p);
        if i == 0 {
            stroke.move_to(p);
        } else {
            stroke.line_to(p);
        }
    }
    area.line_to(Point::new(strip_x + 90.0, 120.0));
    area.close();
    scope.draw_path(
        &area,
        Brush::solid(Color(0.15, 0.45, 0.85, 0.25)),
        DrawStyle::Fill,
    );
    scope.draw_path(
        &stroke,
        Brush::solid(Color(0.15, 0.45, 0.85, 1.0)),
        DrawStyle::Stroke(Stroke::new(1.5)),
    );
    // Edges on pixel centers and 1/8192-px offsets (12.5001220703125 maps back
    // to itself at viewport 4096 and to 12.5 at 8192).
    let span_px = 48.0_f32;
    let band_margin = 0.5_f32 + 1.0 / 16.0;
    let reach = band_margin * (span_px * span_px + span_px * span_px).sqrt() / span_px;
    let offsets = [
        0.0_f32,
        1.0 / 8192.0,
        -1.0 / 8192.0,
        1.0 / 4096.0,
        -1.0 / 4096.0,
        1.0 / 512.0,
        -1.0 / 512.0,
        1.0 / 256.0,
        -1.0 / 256.0,
        1.0 / 32.0,
        -1.0 / 32.0,
    ];
    for (band, fine) in offsets.into_iter().enumerate() {
        let (x0, y0) = (
            (strip_x * s + 6.5 + band as f32 * 24.0) / s,
            (12.5 + reach + fine) / s,
        );
        let span = span_px / s;
        let mut tri = Path::new();
        tri.move_to(Point::new(x0, y0));
        tri.line_to(Point::new(x0 + span, y0 + span));
        tri.line_to(Point::new(x0, y0 + span));
        tri.close();
        scope.draw_path(
            &tri,
            Brush::solid(Color(0.9, 0.2, 0.2, 1.0)),
            DrawStyle::Fill,
        );
        let (hx0, hy0) = (
            (strip_x * s + 6.0 + band as f32 * 24.0) / s,
            (12.5 + band_margin + fine) / s,
        );
        let mut htri = Path::new();
        htri.move_to(Point::new(hx0, hy0));
        htri.line_to(Point::new(hx0 + 18.0 / s, hy0));
        htri.line_to(Point::new(hx0 + 9.0 / s, hy0 + 24.0 / s));
        htri.close();
        scope.draw_path(
            &htri,
            Brush::solid(Color(0.2, 0.7, 0.3, 1.0)),
            DrawStyle::Fill,
        );
    }
}

#[composable]
fn BoundaryCards(count: MutableState<u32>, frame: MutableState<u32>) {
    Box(
        Modifier::empty()
            .size_points(BOUNDARY_WIDTH as f32, BOUNDARY_HEIGHT as f32)
            .background(PAGE),
        BoxSpec::default(),
        move || {
            let (count, frame) = (count.get(), frame.get());
            for index in 0..count {
                // Each card is 1288x680 device pixels: with a shelf width of
                // 2560 only one fits per shelf, so 7 cards require 4760 pixels
                // of height and cross the 4096 atlas boundary.
                Box(
                    Modifier::empty()
                        .size_points(644.0, 340.0)
                        .graphics_layer_value(GraphicsLayer {
                            compositing_strategy: CompositingStrategy::Offscreen,
                            ..Default::default()
                        }),
                    BoxSpec::default(),
                    move || {
                        Canvas(Modifier::empty().size_points(644.0, 340.0), move |scope| {
                            draw_boundary_card(scope, index, frame);
                        });
                    },
                );
            }
        },
    );
}

fn boundary_cards_shell(
    renderer: WgpuRenderer,
) -> (AppShell<WgpuRenderer>, MutableState<u32>, MutableState<u32>) {
    let states: Rc<RefCell<Option<CardStates>>> = Rc::new(RefCell::new(None));
    let states_for_app = Rc::clone(&states);
    let mut shell = AppShell::new_with_size_and_density(
        renderer,
        location_key(file!(), line!(), column!()),
        move || {
            let count = cranpose_core::rememberMutableStateOf(|| 2u32);
            let frame = cranpose_core::rememberMutableStateOf(|| 0u32);
            *states_for_app.borrow_mut() = Some((count, frame));
            BoundaryCards(count, frame);
        },
        (
            BOUNDARY_WIDTH * BOUNDARY_DENSITY,
            BOUNDARY_HEIGHT * BOUNDARY_DENSITY,
        ),
        (BOUNDARY_WIDTH as f32, BOUNDARY_HEIGHT as f32),
        BOUNDARY_DENSITY as f32,
    );
    shell.update();
    let (count, frame) = states.borrow().as_ref().copied().expect("states captured");
    (shell, count, frame)
}

#[composable]
fn BatchingCards(count: MutableState<u32>, frame: MutableState<u32>) {
    Box(
        Modifier::empty()
            .size_points(CARDS_WIDTH as f32, CARDS_HEIGHT as f32)
            .background(PAGE),
        BoxSpec::default(),
        move || {
            let (count, frame) = (count.get(), frame.get());
            for index in 0..count {
                let top = 2.0 + (index % 5) as f32 * 34.0;
                let left = 4.0 + (index / 5) as f32 * 100.0;
                Box(
                    Modifier::empty()
                        .offset(left, top)
                        .size_points(90.0, 30.0)
                        .graphics_layer_value(GraphicsLayer {
                            compositing_strategy: CompositingStrategy::Offscreen,
                            ..Default::default()
                        })
                        .background(Color(0.96, 0.97, 0.99, 1.0))
                        .rounded_corners(4.0),
                    BoxSpec::new().content_alignment(Alignment::CENTER),
                    move || {
                        Text(
                            format!("c{index}-{frame}"),
                            Modifier::empty(),
                            TextStyle::from_span_style(SpanStyle {
                                color: Some(Color(0.15, 0.2, 0.3, 1.0)),
                                font_size: TextUnit::Sp(11.0),
                                ..Default::default()
                            }),
                        );
                    },
                );
            }
        },
    );
}

fn batching_cards_shell(
    renderer: WgpuRenderer,
) -> (AppShell<WgpuRenderer>, MutableState<u32>, MutableState<u32>) {
    let states: Rc<RefCell<Option<CardStates>>> = Rc::new(RefCell::new(None));
    let states_for_app = Rc::clone(&states);
    let mut shell = AppShell::new_with_size_and_density(
        renderer,
        location_key(file!(), line!(), column!()),
        move || {
            let count = cranpose_core::rememberMutableStateOf(|| 2u32);
            let frame = cranpose_core::rememberMutableStateOf(|| 0u32);
            *states_for_app.borrow_mut() = Some((count, frame));
            BatchingCards(count, frame);
        },
        (CARDS_WIDTH * CARDS_DENSITY, CARDS_HEIGHT * CARDS_DENSITY),
        (CARDS_WIDTH as f32, CARDS_HEIGHT as f32),
        CARDS_DENSITY as f32,
    );
    shell.update();
    let (count, frame) = states.borrow().as_ref().copied().expect("states captured");
    (shell, count, frame)
}

fn step_cards(
    shell: &mut AppShell<WgpuRenderer>,
    (count, frame): CardStates,
    (width, height): (u32, u32),
    cards: u32,
    index: u32,
) -> (RenderStatsSnapshot, CapturedFrame) {
    shell.debug_enter_app_context(|| {
        count.set(cards);
        frame.set(index);
    });
    support::update_and_capture(shell, width, height)
}

#[test]
fn atlas_members_draw_equal_bytes_in_different_atlas_sizes() {
    let Ok((_lock, tall_renderer)) = support::headless_renderer_parts() else {
        eprintln!("skipping (headless WGPU init failed)");
        return;
    };
    let size = (
        BOUNDARY_WIDTH * BOUNDARY_DENSITY,
        BOUNDARY_HEIGHT * BOUNDARY_DENSITY,
    );
    let (mut tall, t_count, t_frame) = boundary_cards_shell(tall_renderer);
    let (mut small, s_count, s_frame) = boundary_cards_shell(
        support::headless_renderer_beside_locked().expect("reference renderer"),
    );
    let (tall_states, small_states) = ((t_count, t_frame), (s_count, s_frame));
    // Seven 1288x680 cards need 4760 px of height, crossing the 4096 atlas
    // boundary: packing splits into two atlases capped at 4096 instead of
    // growing past 4096 and shifting the clip-space projection.
    support::settle(|| step_cards(&mut tall, tall_states, size, 7, 0));
    support::wait_for_background_compiler_idle();
    let (tall_seven, _) = step_cards(&mut tall, tall_states, size, 7, 1);
    support::settle(|| step_cards(&mut small, small_states, size, 2, 0));
    support::wait_for_background_compiler_idle();
    let (small_two, _) = step_cards(&mut small, small_states, size, 2, 1);
    assert_eq!(tall_seven.isolated_layer_renders, 7);
    assert!(
        tall_seven.pass_count > small_two.pass_count,
        "seven 1288x680 cards must split past 4096 ({} vs {} passes)",
        tall_seven.pass_count,
        small_two.pass_count,
    );
    for index in 2..8 {
        let (tall_stats, tall_bytes) = step_cards(&mut tall, tall_states, size, 2, index);
        let (small_stats, small_bytes) = step_cards(&mut small, small_states, size, 2, index);
        assert_eq!(tall_stats.isolated_layer_renders, 2);
        assert_eq!(small_stats.isolated_layer_renders, 2);
        assert!(
            tall_stats.pass_pixels > small_stats.pass_pixels,
            "grown renderer must keep its 4096-tall atlas ({} vs {})",
            tall_stats.pass_pixels,
            small_stats.pass_pixels,
        );
        support::assert_same_bytes(
            &format!("boundary atlas frame {index}"),
            size.0,
            &small_bytes.pixels,
            &tall_bytes.pixels,
        );
    }
}

#[test]
fn browser_webgpu_atlas_keeps_member_batching() {
    let Ok((_lock, browser_renderer)) =
        support::browser_renderer_parts_for(wgpu::TextureFormat::Bgra8UnormSrgb)
    else {
        eprintln!("skipping (headless WGPU init failed)");
        return;
    };
    let size = (CARDS_WIDTH * CARDS_DENSITY, CARDS_HEIGHT * CARDS_DENSITY);
    let (mut browser, b_count, b_frame) = batching_cards_shell(browser_renderer);
    let (mut native, n_count, n_frame) = batching_cards_shell(
        support::headless_renderer_beside_locked().expect("reference renderer"),
    );
    let (b_states, n_states) = ((b_count, b_frame), (n_count, n_frame));
    support::settle(|| step_cards(&mut browser, b_states, size, 2, 0));
    support::wait_for_background_compiler_idle();
    let (two_stats, _) = step_cards(&mut browser, b_states, size, 2, 1);
    support::settle(|| step_cards(&mut browser, b_states, size, 6, 2));
    support::wait_for_background_compiler_idle();
    let (six_stats, browser_bytes) = step_cards(&mut browser, b_states, size, 6, 3);
    support::settle(|| step_cards(&mut native, n_states, size, 6, 2));
    support::wait_for_background_compiler_idle();
    let (_, native_bytes) = step_cards(&mut native, n_states, size, 6, 3);
    assert_eq!(
        (
            two_stats.isolated_layer_renders,
            six_stats.isolated_layer_renders
        ),
        (2, 6),
    );
    assert_eq!(six_stats.pass_count, two_stats.pass_count);
    assert_eq!(six_stats.shape_passes, two_stats.shape_passes);
    assert_eq!(six_stats.text_passes, two_stats.text_passes);
    assert_eq!(
        six_stats.draw_calls,
        two_stats.draw_calls + 4,
        "adding four cards must add only four composites (two={} six={})",
        two_stats.draw_calls,
        six_stats.draw_calls,
    );
    support::assert_same_bytes(
        "browser webgpu six batched cards",
        size.0,
        &native_bytes.pixels,
        &browser_bytes.pixels,
    );
}
