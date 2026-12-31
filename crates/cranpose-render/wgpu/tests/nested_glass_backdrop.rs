// Glass inside glass reads the glass beneath it, whatever layer either of
// them draws in: a dialog that swells under a finger still lies behind its
// buttons, and so it does behind a button that swells.

use std::sync::atomic::{AtomicU32, Ordering};

use cranpose_liquid::{Glass, LiquidModifierExt, LiquidShape, LiquidTheme, LiquidThemeSpec};
use support::page::*;

use crate::support;

const FRAME: u32 = 240;
const DIALOG: [f32; 4] = [20.0, 20.0, 200.0, 200.0];
const BUTTON: [f32; 4] = [40.0, 80.0, 120.0, 40.0];
// A place in the middle of the button, away from its edge.
const FACE: [usize; 4] = [92, 112, 56, 16];
const STRIPE: f32 = 4.0;
// Enough for a layer of its own, too little to move the face off the stripes.
const SWELL: f32 = 1.004;

static DIALOG_SCALE: AtomicU32 = AtomicU32::new(0);
static BUTTON_SCALE: AtomicU32 = AtomicU32::new(0);

fn scaled(scale: &'static AtomicU32) -> Modifier {
    Modifier::empty().graphics_layer_block(move |layer| {
        layer.scale = f32::from_bits(scale.load(Ordering::Relaxed));
    })
}

#[composable]
fn DialogPage() {
    LiquidTheme(LiquidThemeSpec::default(), || {
        FramePage(FRAME, FRAME, Color::WHITE, || {
            for stripe in 0..(FRAME as usize / 8) {
                let at = [0.0, stripe as f32 * 2.0 * STRIPE, FRAME as f32, STRIPE];
                Box(
                    rect_modifier(at).background(Color::BLACK),
                    BoxSpec::new(),
                    || {},
                );
            }
            let blurred = Glass::regular()
                .shape(LiquidShape::RoundedRect(20.0))
                .blur_radius(24.0)
                .shadow(false);
            let dialog = rect_modifier(DIALOG)
                .then(scaled(&DIALOG_SCALE))
                .glass_effect(blurred);
            Box(dialog, BoxSpec::new(), || {
                let clear = Glass::regular()
                    .shape(LiquidShape::Capsule)
                    .blur_radius(0.0)
                    .shadow(false);
                let button = rect_modifier(BUTTON)
                    .then(scaled(&BUTTON_SCALE))
                    .glass_effect(clear);
                Box(button, BoxSpec::new(), || {});
            });
        });
    });
}

// The darkest and the brightest green on the face of the button.
fn face(dialog: f32, button: f32) -> Option<(u8, u8)> {
    DIALOG_SCALE.store(dialog.to_bits(), Ordering::Relaxed);
    BUTTON_SCALE.store(button.to_bits(), Ordering::Relaxed);
    let (frame, _) = support::warm_app_frame(DialogPage, FRAME, FRAME)?;
    let [left, top, width, height] = FACE;
    let greens = (top..top + height).flat_map(|y| {
        let row = y * FRAME as usize;
        (left..left + width).map(move |x| (row + x) * 4 + 1)
    });
    let greens = greens.map(|at| frame.pixels[at]);
    Some((greens.clone().min()?, greens.max()?))
}

// The stripes behind the dialog are blurred, so its button shows an even
// face. A button that read the page beneath the dialog would show them, and
// one that read nothing would show no glass at all.
#[test]
fn a_button_shows_the_glass_of_its_dialog_while_either_swells() {
    let Some((dark, bright)) = face(1.0, 1.0) else {
        return;
    };
    assert!(bright - dark < 16, "the dialog blurs: {dark}..{bright}");
    for (dialog, button) in [(SWELL, 1.0), (1.0, SWELL), (SWELL, SWELL)] {
        let (low, high) = face(dialog, button).expect("headless WGPU init failed mid-suite");
        assert!(
            low.abs_diff(dark) < 8 && high.abs_diff(bright) < 8,
            "dialog at {dialog}, button at {button}: {low}..{high}, at rest {dark}..{bright}"
        );
    }
}
