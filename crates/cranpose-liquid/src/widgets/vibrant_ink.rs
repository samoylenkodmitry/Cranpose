use cranpose_ui_graphics::Color;

use crate::theme::LiquidColors;

// Native mixes the red of a destructive label with the glass under it. A dark
// face adds 57% of itself. A light one takes a share of what it lacks to white
// from each channel.
const DARK_GAIN: f32 = 0.57;
const LIGHT_LOSS: [f32; 3] = [0.55, 0.33, 0.31];

// The ink of a destructive label over a face that reads `face`, from 0 to 1.
pub(super) fn destructive_ink(colors: &LiquidColors, face: f32) -> Color {
    let ink = colors.destructive;
    let change = if colors.is_dark {
        [DARK_GAIN * face; 3]
    } else {
        LIGHT_LOSS.map(|loss| loss * (face - 1.0))
    };
    Color(
        (ink.r() + change[0]).clamp(0.0, 1.0),
        (ink.g() + change[1]).clamp(0.0, 1.0),
        (ink.b() + change[2]).clamp(0.0, 1.0),
        ink.a(),
    )
}
