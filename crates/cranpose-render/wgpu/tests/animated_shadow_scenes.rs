// Blurred drop shadows whose colour changes every frame blur again each
// frame through the scenes the renderer keeps for its shadows: after the
// first frames the renderer builds no frame scenes, each of which takes a
// bank on the heap.

use std::{cell::RefCell, rc::Rc};

use cranpose_app_shell::AppShell;
use cranpose_core::{MutableState, location_key, mutableStateOf};
use cranpose_render_wgpu::WgpuRenderer;
use cranpose_ui::{LayerShape, RoundedCornerShape};
use support::page::*;

use crate::support;

const FRAME: u32 = 160;
// The cards, each casting its own shadow.
const CARDS: u32 = 3;
// The frames that change the shadows' colour.
const FRAMES: i32 = 12;

// `CARDS` white cards in a column, each casting a shadow blurred 8 points
// whose darkness `tint` picks.
#[composable]
fn Cards(tint: MutableState<i32>) {
    FramePage(FRAME, FRAME, Color(0.85, 0.85, 0.9, 1.0), move || {
        for card in 0..CARDS {
            Box(
                rect_modifier([30.0, 12.0 + card as f32 * 48.0, 90.0, 32.0])
                    .drop_shadow(
                        LayerShape::Rounded(RoundedCornerShape::uniform(8.0)),
                        move |shadow| {
                            shadow.radius = 8.0;
                            shadow.offset.y = 3.0;
                            shadow.color = Color(0.0, 0.0, 0.0, 0.3 + tint.get() as f32 * 0.03);
                        },
                    )
                    .background(Color::WHITE),
                BoxSpec::default(),
                || {},
            );
        }
    });
}

const PAGE_BLUE_BYTE: u8 = 230;

// Sample slice directly beneath `card`'s white body inside its drop shadow.
fn shadow_row(pixels: &[u8], card: u32) -> &[u8] {
    let y = (12 + card * 48 + 33) as usize;
    let start = (y * FRAME as usize + 34) * 4;
    let end = (y * FRAME as usize + 116) * 4;
    &pixels[start..end]
}

// Draws one frame. Returns scenes built so far with shadow cache counts plus pixels.
fn frame(shell: &mut AppShell<WgpuRenderer>) -> (u64, u32, u32, Vec<u8>) {
    shell.update();
    let capture = shell
        .renderer()
        .capture_frame(FRAME, FRAME)
        .expect("the frame draws");
    let stats = shell.renderer().last_frame_stats().expect("frame stats");
    let built = shell
        .renderer()
        .debug_cpu_allocation_stats()
        .frame_scenes_built;
    (
        built,
        stats.shadow_shape_cache_misses,
        stats.shadow_shape_cache_hits,
        capture.pixels,
    )
}

#[test]
fn animated_blurred_shadows_build_no_frame_scenes() {
    let (_lock, renderer) = match support::headless_renderer_parts() {
        Ok(parts) => parts,
        Err(err) => {
            eprintln!("skipping (headless WGPU init failed): {err}");
            return;
        }
    };
    let remembered: Rc<RefCell<Option<MutableState<i32>>>> = Rc::new(RefCell::new(None));
    let remembered_by_app = Rc::clone(&remembered);
    let mut shell = AppShell::new(renderer, location_key(file!(), line!(), column!()), {
        move || {
            let tint = cranpose_core::remember(|| mutableStateOf(0)).with(|tint| *tint);
            *remembered_by_app.borrow_mut() = Some(tint);
            Cards(tint);
        }
    });
    shell.set_viewport(FRAME as f32, FRAME as f32);
    shell.set_buffer_size(FRAME, FRAME);
    let tint = (*remembered.borrow()).expect("the page remembers its tint");
    let mut built_by_frame = Vec::new();
    let mut first_step_shadow = None;
    let mut last_step_shadow = None;
    for step in 0..=FRAMES {
        tint.set(step);
        let (built, misses, hits, pixels) = frame(&mut shell);
        if step > 0 {
            // All three cards share the same 90x32 size at integer offsets.
            // Their blur radius (8), offset (y = 3) and shadow color also match.
            // Card 0 blurs the tint once; the other two reuse it.
            assert_eq!(misses, 1, "frame {step} blurs the shared shadow once");
            assert_eq!(
                hits,
                CARDS - 1,
                "frame {step} reuses the blurred shadow for matching cards"
            );
            let reference = shadow_row(&pixels, 0);
            assert!(
                reference
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .all(|px| px[2] < PAGE_BLUE_BYTE),
                "frame {step} darkens the shadow beneath card 0"
            );
            for card in 1..CARDS {
                assert_eq!(
                    shadow_row(&pixels, card),
                    reference,
                    "frame {step} card {card} draws the same blurred shadow as card 0"
                );
            }
            if step == 1 {
                first_step_shadow = Some(reference[2]);
            }
            if step == FRAMES {
                last_step_shadow = Some(reference[2]);
            }
        }
        built_by_frame.push(built);
    }
    assert!(
        last_step_shadow.expect("final shadow") < first_step_shadow.expect("first shadow"),
        "shared blurred shadow darkens as tint increases"
    );
    let settled = &built_by_frame[3..];
    assert!(
        settled.iter().all(|&built| built == settled[0]),
        "frame scenes built after each frame: {built_by_frame:?}"
    );
}
