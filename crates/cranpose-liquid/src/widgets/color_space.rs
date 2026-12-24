// The colors of the color panel: the grid's, and the place of a color in the
// spectrum.

use cranpose_ui_graphics::Color;

pub(super) const COLUMNS: usize = 12;
pub(super) const ROWS: usize = 10;

// The grid of the iOS 27.2 panel, read from the simulator's picture.
pub(super) const GRID: [[u32; COLUMNS]; ROWS] = [
    [
        0xFFFFFF, 0xEBEBEB, 0xD6D6D6, 0xC2C2C2, 0xADADAD, 0x999999, 0x858585, 0x707070, 0x5C5C5C,
        0x474747, 0x333333, 0x000000,
    ],
    [
        0x00374A, 0x011D57, 0x11053B, 0x2E063D, 0x3C071B, 0x5C0701, 0x5A1C00, 0x583300, 0x563D00,
        0x666100, 0x4F5504, 0x263E0F,
    ],
    [
        0x004D65, 0x012F7B, 0x1A0A52, 0x450D59, 0x551029, 0x831100, 0x7B2900, 0x7A4A00, 0x785800,
        0x8D8602, 0x6F760A, 0x38571A,
    ],
    [
        0x016E8F, 0x0042A9, 0x2C0977, 0x61187C, 0x791A3D, 0xB51A00, 0xAD3E00, 0xA96800, 0xA67B01,
        0xC4BC00, 0x9BA50E, 0x4E7A27,
    ],
    [
        0x008CB4, 0x0056D6, 0x371A94, 0x7A219E, 0x99244F, 0xE22400, 0xDA5100, 0xD38301, 0xD19D01,
        0xF5EC00, 0xC3D117, 0x669D34,
    ],
    [
        0x00A1D8, 0x0061FE, 0x4D22B2, 0x982ABC, 0xB92D5D, 0xFF4015, 0xFF6A00, 0xFFAB01, 0xFDC700,
        0xFEFB41, 0xD9EC37, 0x76BB40,
    ],
    [
        0x01C7FC, 0x3A87FE, 0x5E30EB, 0xBE38F3, 0xE63B7A, 0xFF6250, 0xFF8648, 0xFEB43F, 0xFECB3E,
        0xFFF76B, 0xE4EF65, 0x96D35F,
    ],
    [
        0x52D6FC, 0x74A7FF, 0x864FFE, 0xD357FE, 0xEE719E, 0xFF8C82, 0xFFA57D, 0xFFC777, 0xFFD977,
        0xFFF994, 0xEAF28F, 0xB1DD8B,
    ],
    [
        0x93E3FD, 0xA7C6FF, 0xB18CFE, 0xE292FE, 0xF4A4C0, 0xFFB5AF, 0xFFC5AB, 0xFFD9A8, 0xFEE4A8,
        0xFFFBB9, 0xF2F7B7, 0xCDE8B5,
    ],
    [
        0xCBF0FF, 0xD3E2FF, 0xD9C9FE, 0xEFCAFF, 0xF9D3E0, 0xFFDBD8, 0xFFE2D6, 0xFFECD4, 0xFFF2D5,
        0xFEFCDD, 0xF7FADB, 0xDFEED4,
    ],
];

// The share of white, and of the full hue on the dark half, at every eighth of
// the way from an end of the spectrum to its middle line, by its picture.
pub(super) const FADE: [f32; 9] = [1.0, 0.95, 0.862, 0.745, 0.602, 0.441, 0.274, 0.114, 0.0];
// How far the hue went from one primary or secondary color to the next at every
// quarter of the way.
pub(super) const TURN: [f32; 5] = [0.0, 0.096, 0.406, 0.808, 1.0];

pub(super) fn color_of(rgb: u32) -> Color {
    let [_, r, g, b] = rgb.to_be_bytes();
    Color::from_rgb_u8(r, g, b)
}

pub(super) fn rgb_of(color: Color) -> u32 {
    channels(color)
        .into_iter()
        .fold(0, |rgb, channel| (rgb << 8) | whole(channel, 255))
}

// The name of a color for readers.
pub(super) fn hex_code(color: Color) -> String {
    format!("#{:06X}", rgb_of(color))
}

pub(super) fn channels(color: Color) -> [f32; 3] {
    [color.r(), color.g(), color.b()]
}

// The whole number nearest to `share`, from 0 to 1, of `largest`.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a share of `largest` lies from 0 to `largest`"
)]
pub(super) fn whole(share: f32, largest: u32) -> u32 {
    (share.clamp(0.0, 1.0) * largest as f32).round() as u32
}

// The color of the spectrum's middle line at `hue`, from red at 0 back to red
// at 1.
pub(super) fn hue_color(hue: f32) -> Color {
    let turns = hue.clamp(0.0, 1.0) * 6.0;
    let sector = turns.floor().min(5.0);
    let on = sample(&TURN, turns - sector);
    let off = sample(&TURN, 1.0 - (turns - sector));
    let [r, g, b] = if sector < 1.0 {
        [1.0, on, 0.0]
    } else if sector < 2.0 {
        [off, 1.0, 0.0]
    } else if sector < 3.0 {
        [0.0, 1.0, on]
    } else if sector < 4.0 {
        [0.0, off, 1.0]
    } else if sector < 5.0 {
        [on, 0.0, 1.0]
    } else {
        [1.0, 0.0, off]
    };
    Color::rgb(r, g, b)
}

// A place in the spectrum: `hue` from its top to its bottom, `shade` from white
// at 0 over the full hue at 0.5 to black at 1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct SpectrumPlace {
    pub(super) hue: f32,
    pub(super) shade: f32,
}

impl SpectrumPlace {
    pub(super) fn color(self) -> Color {
        let shade = self.shade.clamp(0.0, 1.0) * 2.0;
        let (white, kept) = if shade < 1.0 {
            (sample(&FADE, shade), 1.0)
        } else {
            (0.0, sample(&FADE, shade - 1.0))
        };
        let [r, g, b] =
            channels(hue_color(self.hue)).map(|channel| (channel + (1.0 - channel) * white) * kept);
        Color::rgb(r, g, b)
    }

    // Where `color` stands. A color that the spectrum lacks stands beside those
    // of its hue and lightness.
    pub(super) fn of(color: Color) -> Self {
        let [r, g, b] = channels(color);
        let (least, most) = (r.min(g).min(b), r.max(g).max(b));
        let lightness = least + most;
        let shade = if lightness >= 1.0 {
            place(&FADE, lightness - 1.0) * 0.5
        } else {
            0.5 + place(&FADE, lightness) * 0.5
        };
        let spread = most - least;
        if spread <= 0.0 {
            return Self { hue: 0.0, shade };
        }
        let [r, g, b] = [r, g, b].map(|channel| place(&TURN, (channel - least) / spread));
        let turns = if r >= 1.0 && b <= 0.0 {
            g
        } else if g >= 1.0 && b <= 0.0 {
            2.0 - r
        } else if g >= 1.0 {
            2.0 + b
        } else if b >= 1.0 && r <= 0.0 {
            4.0 - g
        } else if b >= 1.0 {
            4.0 + r
        } else {
            6.0 - b
        };
        Self {
            hue: turns / 6.0,
            shade,
        }
    }
}

// The value of a table of even steps at `share` of its length.
fn sample(table: &[f32], share: f32) -> f32 {
    let mut at = share.clamp(0.0, 1.0) * (table.len() - 1) as f32;
    for ends in table.windows(2) {
        if at <= 1.0 {
            return ends[0] + (ends[1] - ends[0]) * at;
        }
        at -= 1.0;
    }
    table[table.len() - 1]
}

// The share of the length of a rising or falling table where it holds `value`.
fn place(table: &[f32], value: f32) -> f32 {
    let steps = table.len() - 1;
    for (step, ends) in table.windows(2).enumerate() {
        let share = (value - ends[0]) / (ends[1] - ends[0]);
        if (0.0..=1.0).contains(&share) {
            return (step as f32 + share) / steps as f32;
        }
    }
    if (value > table[0]) == (table[steps] > table[0]) {
        1.0
    } else {
        0.0
    }
}
