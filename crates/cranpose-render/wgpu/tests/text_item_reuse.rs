use std::{cell::RefCell, rc::Rc};

use cranpose_app_shell::AppShell;
use cranpose_core::{MutableState, location_key};
use cranpose_render_wgpu::{CapturedFrame, RenderStatsSnapshot};
use cranpose_ui::{
    Box, BoxSpec, Color, CompositingStrategy, GraphicsLayer, Modifier, Text, TextStyle, composable,
    text::{SpanStyle, TextUnit},
};

use crate::support;

const FRAME_WIDTH: u32 = 320;
const FRAME_HEIGHT: u32 = 220;
const PAGE: Color = Color(0.06, 0.08, 0.12, 1.0);
const INK: Color = Color(0.95, 0.92, 0.84, 1.0);

#[derive(Clone, Copy, PartialEq)]
struct ProbeState {
    x: f32,
    y: f32,
    clip_width: f32,
    clip_height: f32,
    font_size: f32,
    alpha: f32,
    rotation_z: f32,
    phase: u32,
    // How often the label stands in the text.
    repeats: usize,
}

impl ProbeState {
    fn base() -> Self {
        Self {
            x: 16.3,
            y: 20.4,
            clip_width: 240.0,
            clip_height: 80.0,
            font_size: 16.0,
            alpha: 1.0,
            rotation_z: 0.0,
            phase: 0,
            repeats: 1,
        }
    }
}

#[composable]
fn TextReuseProbe(state: MutableState<ProbeState>) {
    let current = state.get();
    Box(
        Modifier::empty()
            .size_points(FRAME_WIDTH as f32, FRAME_HEIGHT as f32)
            .background(PAGE),
        BoxSpec::default(),
        move || {
            let mut container = Modifier::empty()
                .absolute_offset(current.x, current.y)
                .size_points(current.clip_width, current.clip_height)
                .clip_to_bounds();
            if current.rotation_z.to_bits() != 0.0f32.to_bits() {
                container = container.graphics_layer(move || GraphicsLayer {
                    rotation_z: current.rotation_z,
                    ..GraphicsLayer::default()
                });
            }
            let text_modifier = if current.alpha.to_bits() != 1.0f32.to_bits() {
                Modifier::empty().graphics_layer(move || GraphicsLayer {
                    alpha: current.alpha,
                    compositing_strategy: CompositingStrategy::ModulateAlpha,
                    ..GraphicsLayer::default()
                })
            } else {
                Modifier::empty()
            };
            Box(container, BoxSpec::default(), move || {
                let label = if current.phase == 0 {
                    "Sphinx of black quartz 12345".to_string()
                } else {
                    format!("Tick {:04} quote +1.23%", current.phase)
                };
                Text(
                    label.repeat(current.repeats),
                    text_modifier.clone(),
                    TextStyle::from_span_style(SpanStyle {
                        color: Some(INK),
                        font_size: TextUnit::Sp(current.font_size),
                        ..Default::default()
                    }),
                );
            });
        },
    );
}

#[composable]
fn AtlasEvictionProbe(phase: MutableState<u32>) {
    let current = phase.get();
    Box(
        Modifier::empty()
            .size_points(FRAME_WIDTH as f32, FRAME_HEIGHT as f32)
            .background(PAGE),
        BoxSpec::default(),
        move || {
            // Keep the target label mounted across the atlas overflow so its
            // NodeId survives; only atlas-generation invalidation can refresh it.
            Text(
                "Stable label across atlas reset".to_string(),
                Modifier::empty()
                    .absolute_offset(18.0, 28.0)
                    .size_points(280.0, 40.0),
                TextStyle::from_span_style(SpanStyle {
                    color: Some(INK),
                    font_size: TextUnit::Sp(16.0),
                    ..Default::default()
                }),
            );
            if current == 1 {
                // Draw enough distinct large glyphs across multiple sizes after
                // the target label to overflow and reset the glyph atlas.
                let rows = [
                    "ABCDEFGHIJKLMNOP",
                    "QRSTUVWXYZ012345",
                    "abcdefghijklmnop",
                    "qrstuvwxyz6789!@",
                ];
                for size_step in 0..8 {
                    let size = 48.0 + size_step as f32 * 4.0;
                    for (index, row) in rows.into_iter().enumerate() {
                        Text(
                            row.to_string(),
                            Modifier::empty()
                                .absolute_offset(0.0, index as f32 * 44.0)
                                .size_points(FRAME_WIDTH as f32, 60.0),
                            TextStyle::from_span_style(SpanStyle {
                                color: Some(INK),
                                font_size: TextUnit::Sp(size),
                                ..Default::default()
                            }),
                        );
                    }
                }
            }
        },
    );
}

#[composable]
fn RecycledSlotProbe(phase: MutableState<u32>) {
    let current = phase.get();
    let style = TextStyle::from_span_style(SpanStyle {
        color: Some(INK),
        font_size: TextUnit::Sp(18.0),
        ..Default::default()
    });
    Box(
        Modifier::empty()
            .size_points(FRAME_WIDTH as f32, FRAME_HEIGHT as f32)
            .background(PAGE),
        BoxSpec::default(),
        move || {
            match current {
                0 => {
                    Text(
                        "FIRST SLOT TEXT".to_string(),
                        Modifier::empty()
                            .absolute_offset(20.0, 24.0)
                            .size_points(260.0, 40.0),
                        style.clone(),
                    );
                }
                1 => {
                    // Remove the text node so its slot returns to the free list.
                }
                _ => {
                    Text(
                        "RECYCLED SLOT!!".to_string(),
                        Modifier::empty()
                            .absolute_offset(20.0, 24.0)
                            .size_points(260.0, 40.0),
                        style.clone(),
                    );
                }
            }
        },
    );
}

fn render_sequence_with_stats(
    states: &[ProbeState],
    density: f32,
) -> Option<Vec<(CapturedFrame, RenderStatsSnapshot)>> {
    let (_lock, renderer) = match support::headless_renderer_parts() {
        Ok(parts) => parts,
        Err(err) => {
            eprintln!("skipping text item reuse test because headless WGPU init failed: {err}");
            return None;
        }
    };
    let root_key = location_key(file!(), line!(), column!());
    let initial = states[0];
    let holder: Rc<RefCell<Option<MutableState<ProbeState>>>> = Rc::new(RefCell::new(None));
    let holder_for_app = Rc::clone(&holder);
    let mut shell = AppShell::new_with_size_and_density(
        renderer,
        root_key,
        move || {
            let state = cranpose_core::rememberMutableStateOf(|| initial);
            *holder_for_app.borrow_mut() = Some(state);
            TextReuseProbe(state);
        },
        (FRAME_WIDTH, FRAME_HEIGHT),
        (FRAME_WIDTH as f32 / density, FRAME_HEIGHT as f32 / density),
        density,
    );
    let mut frames = Vec::with_capacity(states.len());
    for &next in states {
        if let Some(state) = *holder.borrow() {
            state.set(next);
        }
        shell.update();
        let frame = shell
            .renderer()
            .capture_frame(FRAME_WIDTH, FRAME_HEIGHT)
            .expect("frame capture should succeed");
        let stats = shell
            .renderer()
            .last_frame_stats()
            .expect("frame stats should exist");
        frames.push((frame, stats));
    }
    Some(frames)
}

fn render_sequence(states: &[ProbeState], density: f32) -> Option<Vec<CapturedFrame>> {
    render_sequence_with_stats(states, density)
        .map(|frames| frames.into_iter().map(|(frame, _)| frame).collect())
}

#[test]
fn fractional_pixel_move_matches_fresh_frame() {
    let before = ProbeState::base();
    let after = ProbeState {
        x: before.x + 0.3,
        y: before.y + 0.3,
        ..before
    };
    let Some(frames) = render_sequence(&[before, before, after], 1.0) else {
        return;
    };
    let fresh = render_sequence(&[after], 1.0).expect("headless WGPU init failed mid-suite");
    assert_ne!(
        frames[1].pixels, frames[2].pixels,
        "a 0.3-pixel move across a half-pixel boundary shifts static text by one device pixel"
    );
    assert_eq!(
        frames[2].pixels, fresh[0].pixels,
        "moving a cached text by a fraction of a pixel must match a fresh draw"
    );
}

#[test]
fn clip_change_matches_fresh_frame() {
    let before = ProbeState::base();
    let after = ProbeState {
        clip_width: 68.0,
        ..before
    };
    let Some(frames) = render_sequence(&[before, before, after], 1.0) else {
        return;
    };
    let fresh = render_sequence(&[after], 1.0).expect("headless WGPU init failed mid-suite");
    assert_ne!(
        frames[1].pixels, frames[2].pixels,
        "shrinking the clip must hide the glyphs past its right edge"
    );
    assert_eq!(
        frames[2].pixels, fresh[0].pixels,
        "changing a cached text's clip must match a fresh draw"
    );
}

// A long text draws from quads in a GPU buffer, which cannot cut it to a clip
// under a turn.
#[test]
fn a_long_text_under_a_turning_clip_keeps_its_quads_and_matches_fresh_frame() {
    let before = ProbeState {
        rotation_z: 20.0,
        repeats: 4,
        ..ProbeState::base()
    };
    let after = ProbeState {
        rotation_z: 31.0,
        ..before
    };
    let Some(frames) = render_sequence_with_stats(&[before, before, after], 1.0) else {
        return;
    };
    let fresh = render_sequence(&[after], 1.0).expect("headless WGPU init failed mid-suite");
    let (turned, stats) = &frames[2];
    assert_ne!(frames[1].0.pixels, turned.pixels, "the turn moves the text");
    assert_eq!(
        turned.pixels, fresh[0].pixels,
        "turning a long text's clip must match a fresh draw"
    );
    assert_eq!(
        stats.text_glyph_runs_collected, 0,
        "the turned text takes its quads from the cache"
    );
}

#[test]
fn font_size_change_matches_fresh_frame() {
    let before = ProbeState::base();
    let after = ProbeState {
        font_size: 26.0,
        ..before
    };
    let Some(frames) = render_sequence(&[before, before, after], 1.0) else {
        return;
    };
    let fresh = render_sequence(&[after], 1.0).expect("headless WGPU init failed mid-suite");
    assert_ne!(
        frames[1].pixels, frames[2].pixels,
        "changing font size must redraw larger glyphs"
    );
    assert_eq!(
        frames[2].pixels, fresh[0].pixels,
        "changing a cached text's font size must match a fresh draw"
    );
}

#[test]
fn atlas_eviction_between_frames_redraws_exact_pixels() {
    let (_lock, renderer) = match support::headless_renderer_parts() {
        Ok(parts) => parts,
        Err(err) => {
            eprintln!("skipping atlas eviction text reuse test: {err}");
            return;
        }
    };
    let root_key = location_key(file!(), line!(), column!());
    let holder: Rc<RefCell<Option<MutableState<u32>>>> = Rc::new(RefCell::new(None));
    let holder_for_app = Rc::clone(&holder);
    let mut shell = AppShell::new_with_size_and_density(
        renderer,
        root_key,
        move || {
            let phase = cranpose_core::rememberMutableStateOf(|| 0u32);
            *holder_for_app.borrow_mut() = Some(phase);
            AtlasEvictionProbe(phase);
        },
        (FRAME_WIDTH, FRAME_HEIGHT),
        (FRAME_WIDTH as f32 / 2.0, FRAME_HEIGHT as f32 / 2.0),
        2.0,
    );
    shell.update();
    let before = shell
        .renderer()
        .capture_frame(FRAME_WIDTH, FRAME_HEIGHT)
        .expect("initial capture should succeed");
    // Draw once more to ensure the entry sits warm in the cache.
    shell.update();
    let warm = shell
        .renderer()
        .capture_frame(FRAME_WIDTH, FRAME_HEIGHT)
        .expect("warm capture should succeed");
    let warm_stats = shell
        .renderer()
        .last_frame_stats()
        .expect("warm frame stats");
    assert_eq!(before.pixels, warm.pixels);
    assert_eq!(
        warm_stats.text_glyph_atlas_misses, 0,
        "warm frame must reuse cached atlas glyphs: {warm_stats:?}"
    );
    assert!(
        warm_stats.text_glyph_atlas_hits > 0,
        "warm frame must record atlas glyph hits: {warm_stats:?}"
    );

    let phase = holder.borrow().expect("phase state should exist");
    phase.set(1);
    shell.update();
    let overflow = shell
        .renderer()
        .capture_frame(FRAME_WIDTH, FRAME_HEIGHT)
        .expect("atlas overflow capture should succeed");
    assert_ne!(before.pixels, overflow.pixels);

    phase.set(0);
    shell.update();
    let after = shell
        .renderer()
        .capture_frame(FRAME_WIDTH, FRAME_HEIGHT)
        .expect("post-eviction capture should succeed");
    let after_stats = shell
        .renderer()
        .last_frame_stats()
        .expect("post-eviction frame stats");
    assert!(
        after_stats.text_glyph_atlas_misses > 0,
        "overflow phase must evict the glyph atlas so the label re-rasterizes: {after_stats:?}"
    );
    assert_eq!(
        before.pixels, after.pixels,
        "a text drawn again after glyph atlas eviction must match its pre-eviction pixels"
    );
}

#[test]
fn recycled_node_slot_matches_fresh_frame() {
    let render_phases = |phases: &[u32]| -> Option<Vec<CapturedFrame>> {
        let (_lock, renderer) = match support::headless_renderer_parts() {
            Ok(parts) => parts,
            Err(err) => {
                eprintln!("skipping recycled slot text reuse test: {err}");
                return None;
            }
        };
        let root_key = location_key(file!(), line!(), column!());
        let initial = phases[0];
        let holder: Rc<RefCell<Option<MutableState<u32>>>> = Rc::new(RefCell::new(None));
        let holder_for_app = Rc::clone(&holder);
        let mut shell = AppShell::new(renderer, root_key, move || {
            let phase = cranpose_core::rememberMutableStateOf(|| initial);
            *holder_for_app.borrow_mut() = Some(phase);
            RecycledSlotProbe(phase);
        });
        shell.set_viewport(FRAME_WIDTH as f32, FRAME_HEIGHT as f32);
        shell.set_buffer_size(FRAME_WIDTH, FRAME_HEIGHT);
        let mut out = Vec::with_capacity(phases.len());
        for &next in phases {
            if let Some(state) = *holder.borrow() {
                state.set(next);
            }
            shell.update();
            out.push(
                shell
                    .renderer()
                    .capture_frame(FRAME_WIDTH, FRAME_HEIGHT)
                    .expect("capture should succeed"),
            );
        }
        Some(out)
    };

    let Some(frames) = render_phases(&[0, 0, 1, 2]) else {
        return;
    };
    let fresh = render_phases(&[2]).expect("headless WGPU init failed mid-suite");
    assert_ne!(
        frames[1].pixels, frames[3].pixels,
        "the new text occupying a recycled slot must replace the removed text's pixels"
    );
    assert_eq!(
        frames[3].pixels, fresh[0].pixels,
        "a new text in a recycled node slot must match a fresh draw"
    );
}

#[test]
fn moved_and_stopped_text_reuses_exact_draw_and_matches_fresh_frame() {
    let start = ProbeState {
        x: 16.0,
        y: 20.0,
        ..ProbeState::base()
    };
    let moved = ProbeState {
        x: 48.0,
        y: 36.0,
        ..start
    };
    let Some(frames) = render_sequence_with_stats(&[start, moved, moved], 1.0) else {
        return;
    };
    let fresh = render_sequence(&[moved], 1.0).expect("headless WGPU init failed mid-suite");
    assert_eq!(
        frames[1].0.pixels, fresh[0].pixels,
        "shifted frame must match a fresh draw at the new origin"
    );
    assert_eq!(
        frames[2].0.pixels, fresh[0].pixels,
        "stopped frame must match a fresh draw at the new origin"
    );
    assert!(
        frames[1].1.text_item_shifted_hits >= 1,
        "moving to a new whole-pixel origin shifts the cached run: {:?}",
        frames[1].1
    );
    assert!(
        frames[2].1.text_item_exact_hits >= 1 && frames[2].1.text_item_shifted_hits == 0,
        "a text that moved and stopped must reuse its exact prepared draw without shifting again: {:?}",
        frames[2].1
    );
}

#[test]
fn toggling_alpha_reuses_one_paint_slot_and_matches_fresh_frame() {
    let opaque = ProbeState::base();
    let faded = ProbeState {
        alpha: 0.5,
        ..opaque
    };
    let mut states = Vec::with_capacity(44);
    for _ in 0..20 {
        states.push(opaque);
        states.push(faded);
    }
    states.push(opaque);
    states.push(opaque);
    states.push(faded);
    states.push(faded);
    let Some(frames) = render_sequence_with_stats(&states, 1.0) else {
        return;
    };
    let fresh_opaque =
        render_sequence(&[opaque], 1.0).expect("headless WGPU init failed mid-suite");
    let fresh_faded = render_sequence(&[faded], 1.0).expect("headless WGPU init failed mid-suite");
    let (steady_opaque_frame, steady_opaque_stats) = &frames[frames.len() - 3];
    let (steady_faded_frame, steady_faded_stats) = &frames[frames.len() - 1];
    assert_ne!(steady_opaque_frame.pixels, steady_faded_frame.pixels);
    assert_eq!(steady_opaque_frame.pixels, fresh_opaque[0].pixels);
    assert_eq!(steady_faded_frame.pixels, fresh_faded[0].pixels);
    assert_eq!(
        steady_faded_stats.text_item_paint_slots, 1,
        "repeated alpha changes must allocate and reuse the entry's single paint slot without leaking: {steady_faded_stats:?}"
    );
    assert_eq!(
        steady_opaque_stats.text_item_paint_slots, 1,
        "returning to alpha 1.0 keeps the entry's single reusable paint slot: {steady_opaque_stats:?}"
    );
    assert!(
        steady_opaque_stats.text_item_exact_hits >= 1
            && steady_opaque_stats.text_item_shifted_hits == 0,
        "returning to alpha 1.0 and repeating must hit the exact draw cache: {steady_opaque_stats:?}"
    );
    assert!(
        steady_faded_stats.text_item_exact_hits >= 1
            && steady_faded_stats.text_item_shifted_hits == 0,
        "returning to alpha 0.5 and repeating must hit the exact draw cache: {steady_faded_stats:?}"
    );
}

// Where a letter covers a whole pixel, the alpha of its layer mixes the ink and
// the page, all of 8 bits a channel, to within a step.
#[test]
fn a_faded_text_shows_the_mix_of_its_ink_and_the_page() {
    let state = |alpha: f32| ProbeState {
        clip_width: 300.0,
        clip_height: 180.0,
        font_size: 96.0,
        alpha,
        ..ProbeState::base()
    };
    let alphas: Vec<f32> = (1..=40).map(|step| step as f32 / 40.0).collect();
    let states: Vec<ProbeState> = alphas.iter().map(|&alpha| state(alpha)).collect();
    let Some(frames) = render_sequence(&states, 1.0) else {
        return;
    };
    let (ink, page) = (INK.srgb_8bit(), PAGE.srgb_8bit());
    for (alpha, frame) in alphas.into_iter().zip(frames) {
        let mix = |ink: f32, page: f32| (page + (ink - page) * alpha) * 255.0;
        let wanted = [mix(ink.0, page.0), mix(ink.1, page.1), mix(ink.2, page.2)];
        let brightest = frame
            .pixels
            .as_chunks::<4>()
            .0
            .iter()
            .max_by_key(|pixel| pixel[0]);
        let shown = brightest.expect("a frame has pixels");
        assert!(
            wanted
                .iter()
                .zip(shown)
                .all(|(wanted, &shown)| (wanted - f32::from(shown)).abs() <= 1.0),
            "at an alpha of {alpha} the ink shows as {shown:?} in place of {wanted:?}"
        );
    }
}

#[test]
fn clipped_and_transformed_text_reuses_exact_draw_across_equal_frames() {
    let clipped = ProbeState {
        clip_width: 68.0,
        ..ProbeState::base()
    };
    let Some(clipped_frames) = render_sequence_with_stats(&[clipped, clipped], 1.0) else {
        return;
    };
    let fresh_clipped =
        render_sequence(&[clipped], 1.0).expect("headless WGPU init failed mid-suite");
    assert_eq!(clipped_frames[0].0.pixels, fresh_clipped[0].pixels);
    assert_eq!(clipped_frames[1].0.pixels, fresh_clipped[0].pixels);
    assert!(
        clipped_frames[1].1.text_item_exact_hits >= 1
            && clipped_frames[1].1.text_item_shifted_hits == 0,
        "a clipped text across two equal frames must reuse its exact prepared draw: {:?}",
        clipped_frames[1].1
    );

    let rotated = ProbeState {
        rotation_z: 12.0,
        ..ProbeState::base()
    };
    let Some(rotated_frames) = render_sequence_with_stats(&[rotated, rotated], 1.0) else {
        return;
    };
    let fresh_rotated =
        render_sequence(&[rotated], 1.0).expect("headless WGPU init failed mid-suite");
    assert_eq!(rotated_frames[0].0.pixels, fresh_rotated[0].pixels);
    assert_eq!(rotated_frames[1].0.pixels, fresh_rotated[0].pixels);
    assert!(
        rotated_frames[1].1.text_item_exact_hits >= 1
            && rotated_frames[1].1.text_item_shifted_hits == 0,
        "a transformed text across two equal frames must reuse its exact prepared draw: {:?}",
        rotated_frames[1].1
    );
}

#[test]
fn changing_text_redraws_every_frame_and_reuses_again_once_still() {
    let tick = |phase: u32| ProbeState {
        phase,
        ..ProbeState::base()
    };
    let states = [
        tick(1),
        tick(2),
        tick(3),
        tick(4),
        tick(5),
        tick(5),
        tick(5),
    ];
    let Some(frames) = render_sequence_with_stats(&states, 1.0) else {
        return;
    };
    let fresh_3 = render_sequence(&[tick(3)], 1.0).expect("headless WGPU init failed mid-suite");
    let fresh_5 = render_sequence(&[tick(5)], 1.0).expect("headless WGPU init failed mid-suite");
    assert_eq!(
        frames[2].0.pixels, fresh_3[0].pixels,
        "a text changing every frame must draw its updated glyphs accurately"
    );
    assert_eq!(
        frames[4].0.pixels, fresh_5[0].pixels,
        "the first frame after text stops changing must match a fresh render"
    );
    assert_eq!(
        frames[6].0.pixels, fresh_5[0].pixels,
        "the steady frame after re-admitting volatile text must match a fresh render"
    );
    assert!(
        frames[6].1.text_item_exact_hits >= 1 && frames[6].1.text_item_shifted_hits == 0,
        "a volatile text that settles must re-admit and hit the exact draw cache: {:?}",
        frames[6].1
    );
}

// A text off screen for a second, as a list item scrolled away and back,
// still finds its prepared draw when it returns.
#[test]
fn text_back_on_screen_after_sixty_frames_reuses_its_prepared_draw() {
    let shown = ProbeState::base();
    let away = ProbeState { x: 4000.0, ..shown };
    let mut states = vec![shown];
    states.extend(std::iter::repeat_n(away, 60));
    states.push(shown);
    let Some(frames) = render_sequence_with_stats(&states, 1.0) else {
        return;
    };
    let fresh = render_sequence(&[shown], 1.0).expect("headless WGPU init failed mid-suite");
    let (back, stats) = frames.last().expect("the returning frame");
    assert_eq!(
        back.pixels, fresh[0].pixels,
        "the returning text must match a fresh render"
    );
    assert!(
        stats.text_item_exact_hits + stats.text_item_shifted_hits >= 1,
        "a text back on screen after 60 frames must reuse its prepared draw: {stats:?}"
    );
}

const ROWS: usize = 240;
const ROW_HEIGHT: f32 = 8.0;
const ROWS_ON_SCREEN: usize = 28;

// A page of short rows, each other than the rest, moved up by `scrolled`. A clip
// cuts each row at the left, and a layer fades each third one.
#[composable]
fn LongPage(scrolled: MutableState<f32>, turn: f32) {
    let offset = scrolled.get();
    Box(
        Modifier::empty()
            .size_points(FRAME_WIDTH as f32, FRAME_HEIGHT as f32)
            .background(PAGE)
            .clip_to_bounds(),
        BoxSpec::default(),
        move || {
            let page = Modifier::empty()
                .absolute_offset(-6.0, -offset)
                .size_points(FRAME_WIDTH as f32, ROWS as f32 * ROW_HEIGHT)
                .graphics_layer(move || GraphicsLayer {
                    rotation_z: turn,
                    ..GraphicsLayer::default()
                });
            Box(page, BoxSpec::default(), move || {
                for row in 0..ROWS {
                    let place = Modifier::empty().absolute_offset(0.0, row as f32 * ROW_HEIGHT);
                    let faded = place.clone().graphics_layer(|| GraphicsLayer {
                        alpha: 0.5,
                        compositing_strategy: CompositingStrategy::ModulateAlpha,
                        ..GraphicsLayer::default()
                    });
                    Text(
                        format!(
                            "{row:04} pack my box with five dozen liquor jugs {}",
                            row * 7919
                        ),
                        if row % 3 == 0 { faded } else { place },
                        TextStyle::from_span_style(SpanStyle {
                            color: Some(INK),
                            font_size: TextUnit::Sp(6.0),
                            ..Default::default()
                        }),
                    );
                }
            });
        },
    );
}

fn long_page_frames(offsets: &[f32], turn: f32) -> Vec<(CapturedFrame, RenderStatsSnapshot)> {
    let Ok((_lock, renderer)) = support::headless_renderer_parts() else {
        eprintln!("skipping the long page because headless WGPU init failed");
        return Vec::new();
    };
    let initial = offsets[0];
    let holder: Rc<RefCell<Option<MutableState<f32>>>> = Rc::new(RefCell::new(None));
    let holder_for_app = Rc::clone(&holder);
    let mut shell = AppShell::new(
        renderer,
        location_key(file!(), line!(), column!()),
        move || {
            let scrolled = cranpose_core::rememberMutableStateOf(|| initial);
            *holder_for_app.borrow_mut() = Some(scrolled);
            LongPage(scrolled, turn);
        },
    );
    shell.set_viewport(FRAME_WIDTH as f32, FRAME_HEIGHT as f32);
    shell.set_buffer_size(FRAME_WIDTH, FRAME_HEIGHT);
    let draw = |&offset: &f32| {
        if let Some(scrolled) = *holder.borrow() {
            scrolled.set(offset);
        }
        shell.update();
        let frame = shell
            .renderer()
            .capture_frame(FRAME_WIDTH, FRAME_HEIGHT)
            .expect("a frame of the long page");
        let stats = shell.renderer().last_frame_stats();
        (frame, stats.expect("the stats of the frame"))
    };
    offsets.iter().map(draw).collect()
}

// Scrolls through some eight screens of texts, more than the renderer keeps, and
// back by two. Each place is drawn twice: as the page arrives, and at rest.
#[test]
fn a_scrolled_page_builds_only_the_texts_that_come_on_screen() {
    const ROWS_A_STEP: usize = 4;
    let step = ROWS_A_STEP as f32 * ROW_HEIGHT;
    let down = (0..52).map(|at| at as f32 * step + 3.0);
    let back = (38..51).rev().map(|at| at as f32 * step + 3.0);
    let offsets: Vec<f32> = down.chain(back).flat_map(|at| [at, at]).collect();
    for turn in [0.0, 3.0] {
        let frames = long_page_frames(&offsets, turn);
        for (step, pair) in frames.as_chunks::<2>().0.iter().enumerate() {
            let [(arrived, building), (at_rest, still)] = pair;
            assert_eq!(
                arrived.pixels, at_rest.pixels,
                "step {step} at a turn of {turn}: the page at rest shows what it arrived with"
            );
            let most = if step == 0 {
                ROWS_ON_SCREEN + 2
            } else {
                ROWS_A_STEP + 1
            };
            assert!(
                building.text_glyph_runs_collected as usize <= most
                    && still.text_glyph_runs_collected == 0,
                "step {step} at a turn of {turn}: a text on screen before was built again: \
                 {building:?}, then {still:?}"
            );
        }
        if let (Some(last), Some((shown, _))) = (offsets.last(), frames.last()) {
            let fresh = long_page_frames(&[*last], turn);
            // The place of a turned text that moved can differ from a new one's
            // in the last bit of a float, which tips a pixel by a step.
            let steps = u8::from(turn != 0.0);
            let tipped = (shown.pixels.iter().zip(&fresh[0].0.pixels))
                .filter(|(shown, fresh)| shown != fresh)
                .map(|(shown, fresh)| shown.abs_diff(*fresh));
            assert!(
                tipped.clone().count() <= 12 * usize::from(steps)
                    && tipped.clone().all(|by| by <= steps),
                "a page scrolled at a turn of {turn} shows what a new one does: {} differ",
                tipped.count()
            );
        }
    }
}

#[composable]
fn ReachCutScrollProbe(offset_y: MutableState<f32>) {
    let y = offset_y.get();
    Box(
        Modifier::empty()
            .size_points(FRAME_WIDTH as f32, FRAME_HEIGHT as f32)
            .background(PAGE),
        BoxSpec::default(),
        move || {
            Box(
                Modifier::empty()
                    .absolute_offset(10.0, 20.0)
                    .size_points(200.0, 80.0)
                    .clip_to_bounds(),
                BoxSpec::default(),
                move || {
                    for (index, label) in ["762", "004", "613", "854"].into_iter().enumerate() {
                        Text(
                            label.to_string(),
                            Modifier::empty()
                                .absolute_offset(index as f32 * 16.0, y)
                                .size_points(4.0, 3.0),
                            TextStyle::from_span_style(SpanStyle {
                                color: Some(INK),
                                font_size: TextUnit::Sp(2.6),
                                ..Default::default()
                            }),
                        );
                    }
                },
            );
        },
    );
}

fn reach_cut_scroll_frames(offsets: &[f32]) -> Option<Vec<(CapturedFrame, RenderStatsSnapshot)>> {
    let (_lock, renderer) = match support::headless_renderer_parts() {
        Ok(parts) => parts,
        Err(err) => {
            eprintln!("skipping reach-cut scroll test because headless WGPU init failed: {err}");
            return None;
        }
    };
    let initial = offsets[0];
    let holder: Rc<RefCell<Option<MutableState<f32>>>> = Rc::new(RefCell::new(None));
    let holder_for_app = Rc::clone(&holder);
    let mut shell = AppShell::new_with_size_and_density(
        renderer,
        location_key(file!(), line!(), column!()),
        move || {
            let state = cranpose_core::rememberMutableStateOf(|| initial);
            *holder_for_app.borrow_mut() = Some(state);
            ReachCutScrollProbe(state);
        },
        (FRAME_WIDTH, FRAME_HEIGHT),
        (FRAME_WIDTH as f32, FRAME_HEIGHT as f32),
        1.0,
    );
    let mut out = Vec::with_capacity(offsets.len());
    for &y in offsets {
        if let Some(state) = *holder.borrow() {
            state.set(y);
        }
        shell.update();
        let frame = shell
            .renderer()
            .capture_frame(FRAME_WIDTH, FRAME_HEIGHT)
            .expect("reach-cut frame capture should succeed");
        let stats = shell
            .renderer()
            .last_frame_stats()
            .expect("reach-cut frame stats should exist");
        out.push((frame, stats));
    }
    Some(out)
}

#[test]
fn reach_cut_text_scrolls_and_clips_matching_fresh_frames() {
    // 1) Start inside the clip (reach-only cut cached), 2) move inside clip
    // (shifted reach-cut fast path), 3) hold still (exact reach-cut hit),
    // 4) move to the bottom clip edge (clip cuts tighter than reach),
    // 5) move back inside clip (re-caches reach-only cut), 6) move again.
    let offsets = [16.0, 32.0, 32.0, 79.0, 24.0, 44.0];
    let Some(frames) = reach_cut_scroll_frames(&offsets) else {
        return;
    };
    for (step, (&y, (frame, stats))) in offsets.iter().zip(&frames).enumerate() {
        let fresh = reach_cut_scroll_frames(&[y]).expect("headless WGPU init failed mid-suite");
        assert_eq!(
            frame.pixels, fresh[0].0.pixels,
            "step {step} at y={y} must match a fresh render pixel-for-pixel"
        );
        if step > 0 {
            assert_eq!(
                stats.text_glyph_runs_collected, 0,
                "step {step} at y={y} must reuse cached text runs instead of re-collecting"
            );
        }
    }
    assert!(
        frames[1].1.text_item_shifted_hits >= 4,
        "moving inside the clip must hit shifted cache: {:?}",
        frames[1].1
    );
    assert!(
        frames[2].1.text_item_exact_hits >= 4,
        "holding still after a shifted reach-cut must hit exact cache: {:?}",
        frames[2].1
    );
}
