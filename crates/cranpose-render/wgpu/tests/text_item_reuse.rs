use std::{cell::RefCell, rc::Rc};

use cranpose_app_shell::AppShell;
use cranpose_core::{MutableState, location_key};
use cranpose_render_wgpu::CapturedFrame;
use cranpose_ui::{
    Box, BoxSpec, Color, Modifier, Text, TextStyle, composable,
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
    phase: u32,
}

impl ProbeState {
    fn base() -> Self {
        Self {
            x: 16.3,
            y: 20.4,
            clip_width: 240.0,
            clip_height: 80.0,
            font_size: 16.0,
            phase: 0,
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
            Box(
                Modifier::empty()
                    .absolute_offset(current.x, current.y)
                    .size_points(current.clip_width, current.clip_height)
                    .clip_to_bounds(),
                BoxSpec::default(),
                move || {
                    Text(
                        "Sphinx of black quartz 12345".to_string(),
                        Modifier::empty(),
                        TextStyle::from_span_style(SpanStyle {
                            color: Some(INK),
                            font_size: TextUnit::Sp(current.font_size),
                            ..Default::default()
                        }),
                    );
                },
            );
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
            if current == 1 {
                // Draw enough distinct large glyphs across multiple sizes to
                // overflow and reset the glyph atlas in one frame.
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
            } else {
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

fn render_sequence(states: &[ProbeState], density: f32) -> Option<Vec<CapturedFrame>> {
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
        frames.push(frame);
    }
    Some(frames)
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
