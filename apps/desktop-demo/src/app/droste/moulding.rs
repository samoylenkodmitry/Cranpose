// The picture frame's moulding, as frame makers cut it: an
// ebonised bead, a band of fine flutes, a rippled hollow and a gilt slip
// against the picture. Each pixel is lit from its place on the profile.

use cranpose_ui::ImageBitmap;

use super::painter::{byte, noise, smooth};

// The sides of the frame. Light falls from the upper left, so the top and
// the left side show their outer slopes bright.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Side {
    Top,
    Left,
    Bottom,
    Right,
}

const SIN_LIGHT: f32 = 0.60;
const EBONY: [f32; 3] = [0.200, 0.132, 0.096];
const SHEEN: [f32; 3] = [0.56, 0.45, 0.35];
// Gold in shadow, in even light, in full light and where it mirrors it.
const GOLD: [[f32; 3]; 4] = [
    [0.30, 0.17, 0.05],
    [0.68, 0.46, 0.17],
    [0.95, 0.74, 0.36],
    [1.0, 0.95, 0.74],
];
// Where the gilt slip starts across the moulding, from its outer edge.
const SLIP: f32 = 0.80;

impl Side {
    pub(super) const ALL: [Self; 4] = [Self::Top, Self::Left, Self::Bottom, Self::Right];

    // How much a slope that falls outward faces the light.
    fn faces_light(self) -> f32 {
        match self {
            Self::Top => SIN_LIGHT,
            Self::Left => 0.8 * SIN_LIGHT,
            Self::Bottom => -SIN_LIGHT,
            Self::Right => -0.8 * SIN_LIGHT,
        }
    }

    pub(super) fn upright(self) -> bool {
        matches!(self, Self::Left | Self::Right)
    }
}

// The profile's height at `across` the moulding, in shares of its width.
fn height(across: f32, along: f32) -> f32 {
    let bead = |from: f32, to: f32, tall: f32| {
        let t = ((across - from) / (to - from)).clamp(0.0, 1.0);
        tall * (1.0 - (2.0 * t - 1.0) * (2.0 * t - 1.0)).max(0.0).sqrt()
    };
    if across < 0.15 {
        0.10 + bead(0.0, 0.15, 0.07)
    } else if across < 0.45 {
        // Flutes that run along the frame.
        let rise = 0.13 + 0.05 * smooth(0.15, 0.45, across);
        rise + 0.010 * ((across - 0.15) / 0.30 * 7.0 * std::f32::consts::TAU).sin()
    } else if across < 0.52 {
        0.17 + bead(0.45, 0.52, 0.045)
    } else if across < 0.72 {
        // A hollow with ripples across it.
        let hollow = 0.15 - bead(0.52, 0.72, 0.055);
        hollow + 0.011 * (along * std::f32::consts::TAU / 0.085).sin()
    } else if across < SLIP {
        0.10 + bead(0.72, SLIP, 0.03)
    } else {
        0.055 + bead(SLIP, 1.0, 0.055)
    }
}

// One side `length` by `width` pixels, cut to a mitre at both ends.
pub(super) fn moulding(side: Side, length: u16, width: u16) -> Option<ImageBitmap> {
    let (long, wide) = (usize::from(length), usize::from(width));
    let (columns, rows) = if side.upright() {
        (wide, long)
    } else {
        (long, wide)
    };
    let mut pixels = vec![0; columns * rows * 4];
    let share = 1.0 / f32::from(width);
    let step = 0.5 * share;
    for row in 0..rows {
        for column in 0..columns {
            let (x, y) = (column as f32 + 0.5, row as f32 + 0.5);
            let (along, down) = match side {
                Side::Top => (x, y),
                Side::Bottom => (x, f32::from(width) - y),
                Side::Left => (y, x),
                Side::Right => (y, f32::from(width) - x),
            };
            let mitre = (along - down).min(f32::from(length) - along - down);
            let cover = (mitre + 0.5).clamp(0.0, 1.0);
            if cover <= 0.0 {
                continue;
            }
            let (across, run) = (down * share, along * share);
            let slope = (height(across + step, run) - height(across - step, run)) / (2.0 * step);
            let ripple = (height(across, run + step) - height(across, run - step)) / (2.0 * step);
            let lit = lighting(side, slope, ripple);
            let grain = 0.5 + 0.5 * noise(run * 2.0, across * 34.0, 41);
            let color = if across < SLIP {
                ebony(lit, grain, across)
            } else {
                gilt(side, (run, across))
            };
            let at = (row * columns + column) * 4;
            for (index, channel) in color.into_iter().enumerate() {
                pixels[at + index] = byte(channel * 255.0);
            }
            pixels[at + 3] = byte(cover * 255.0);
        }
    }
    let count = |side: usize| super::painter::narrow(side);
    ImageBitmap::from_rgba8(count(columns), count(rows), pixels).ok()
}

// The light a slope takes: spread, and mirrored toward the viewer.
fn lighting(side: Side, slope: f32, ripple: f32) -> (f32, f32) {
    let up = 1.0 / (1.0 + slope * slope + ripple * ripple).sqrt();
    // A profile that rises inward leans outward.
    let lean = slope * side.faces_light() + 0.25 * ripple;
    let facing = ((0.72 + lean) * up).max(0.0);
    (facing, (facing / 0.93).min(1.0).powi(18))
}

fn ebony((facing, gloss): (f32, f32), grain: f32, across: f32) -> [f32; 3] {
    let wear = 0.74 + 0.40 * grain;
    // The deep joints between the parts of the profile stay black.
    let joint = [0.15, 0.45, 0.52, 0.72, SLIP]
        .iter()
        .map(|at| smooth(0.0, 0.018, (across - at).abs()))
        .fold(1.0, f32::min);
    let spread = 0.22 + 1.15 * facing * facing;
    std::array::from_fn(|index| {
        (EBONY[index] * spread * wear + SHEEN[index] * gloss) * (0.30 + 0.70 * joint)
    })
}

// Burnished leaf over a half round: dark where it turns away, a narrow
// bright line where it mirrors the light.
fn gilt(side: Side, (run, across): (f32, f32)) -> [f32; 3] {
    let round = 2.0 * (across - SLIP) / (1.0 - SLIP) - 1.0;
    let lit = side.faces_light().signum();
    let turned = round + 0.42 * lit;
    let body = (1.0 - 0.62 * turned * turned).max(0.0);
    let line = (-(turned / 0.13) * (turned / 0.13)).exp();
    let bounce = 0.22 * smooth(0.55, 0.95, round * lit);
    let worn =
        0.07 * noise(run * 1.3, across * 7.0, 77) + 0.05 * noise(run * 5.0, across * 19.0, 3);
    let bright = (0.80 + 0.20 * lit) * (0.86 * body + bounce) + worn;
    let ends = smooth(-1.0, -0.86, round) * smooth(1.0, 0.90, round);
    let share = bright.clamp(0.0, 1.0);
    std::array::from_fn(|index| {
        let leaf = if share < 0.5 {
            mix(GOLD[0][index], GOLD[1][index], share * 2.0)
        } else {
            mix(GOLD[1][index], GOLD[2][index], share * 2.0 - 1.0)
        };
        mix(leaf, GOLD[3][index], line * (0.62 + 0.24 * lit)) * (0.30 + 0.70 * ends)
    })
}

fn mix(from: f32, to: f32, share: f32) -> f32 {
    from + (to - from) * share
}
