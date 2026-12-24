use super::{Glass, GlassFaceTone, foreground_is_dark};
use crate::appearance::GlassTintAmount;

// A glass fitted at the default tint amount, at the `amount` of the theme. More
// tint hides the sharp share of the pane and lays white over a light face, or
// black over a dark one from the default on.
pub(super) fn themed(mut glass: Glass, amount: GlassTintAmount) -> Glass {
    let default = GlassTintAmount::default();
    if !glass.follows_tint || amount == default {
        return glass;
    }
    let part = amount.percent() / default.percent();
    glass.tint_amount = glass.tint_amount.and_then(|pane| {
        let fitted = pane.percent();
        GlassTintAmount::from_percent(if part <= 1.0 {
            fitted * part
        } else {
            fitted + (100.0 - fitted) * (part - 1.0)
        })
        .ok()
    });
    let dark = glass
        .foreground
        .is_some_and(|foreground| !foreground_is_dark(foreground));
    let rates = if dark { (0.0, 0.7) } else { (0.4, 0.6) };
    let kept = (1.0 - cover(amount, rates)) / (1.0 - cover(default, rates));
    let white = if dark { 0.0 } else { 1.0 - kept };
    glass.face_tone = glass.face_tone.map(|tone| GlassFaceTone {
        black: tone.black * kept + white,
        white: tone.white * kept + white,
        saturation: tone.saturation * kept,
        max_luminance: 1.0 - (1.0 - tone.max_luminance) * kept,
    });
    glass
}

// How much of a face the white or the black of a tint takes: the first rate of
// the amount up to a half, then the second rate of the rest.
fn cover(amount: GlassTintAmount, (below, above): (f32, f32)) -> f32 {
    let amount = amount.percent() / 100.0;
    below * amount.min(0.5) + above * (amount - 0.5).max(0.0)
}
