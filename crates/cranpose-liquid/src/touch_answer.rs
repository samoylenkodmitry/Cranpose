// How far a glass of a size answers a finger. Every number is measured on the
// interactive glass of iOS 27.2, on 24 sizes from 36 by 36 to 360 by 220 points.

use cranpose_ui_graphics::{GraphicsLayer, Size};

// A glass that is shorter than this on both sides answers as a button.
const BUTTON: f32 = 120.0;
// A smaller glass would outgrow what lies around it.
const MOST_GROWTH: f32 = 0.5;
// The way of the finger that stretches a glass in full.
const FULL_WAY: f32 = 60.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct TouchAnswer {
    // The growth, as a share of the size.
    growth: f32,
    // The most that the glass stretches along the way of the finger.
    strain: f32,
    // How much of the light reaches the whole glass.
    pub(crate) glow: f32,
    // The white light at the finger beside the glow.
    pub(crate) spot: f32,
    // The radius of that light, in dp.
    pub(crate) radius: f32,
}

impl TouchAnswer {
    pub(crate) fn of(size: Size) -> Self {
        let long = size.width.max(size.height);
        let short = size.width.min(size.height);
        let radius = (short * 0.75).clamp(48.0, 72.0);
        if long < BUTTON {
            return Self {
                growth: (16.0 / long.max(1.0)).min(MOST_GROWTH),
                strain: 0.03,
                glow: 1.0,
                spot: 0.875,
                radius,
            };
        }
        // A tall card keeps calm.
        let card = ((short - 130.0) / 30.0).clamp(0.0, 1.0);
        Self {
            growth: (20.0 - short * 0.1).clamp(4.0, 16.0) / long,
            strain: 0.01,
            glow: 1.0 - 0.65 * card,
            spot: 0.3 + 0.17 * card,
            radius,
        }
    }

    // The scale of the glass at a share `lift` of its growth.
    pub(crate) fn scale(&self, lift: f32) -> f32 {
        1.0 + self.growth * lift
    }

    // The layer of a glass of `size` that grew by `lift` and leans after a
    // finger `x`, `y` away from its press.
    pub(crate) fn layer(&self, size: Size, lift: f32, (x, y): (f32, f32)) -> GraphicsLayer {
        let scale = self.scale(lift);
        let distance = x.hypot(y);
        let strain = self.strain * (distance / FULL_WAY).min(1.0).powi(2) * lift;
        let direction = if distance > 0.0 {
            (x / distance, y / distance)
        } else {
            (0.0, 0.0)
        };
        let axial = strain * (direction.0 * direction.0 - direction.1 * direction.1);
        GraphicsLayer {
            scale_x: scale * (1.0 + axial),
            scale_y: scale * (1.0 - axial),
            translation_x: size.width * scale * strain * direction.0,
            translation_y: size.height * scale * strain * direction.1,
            ..Default::default()
        }
    }
}
