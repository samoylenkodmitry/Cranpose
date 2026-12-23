use cranpose::prelude::*;

use super::rememberFrameSeconds;
use crate::data::PALETTE;

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum CardEffect {
    Blur,
    BlurShader,
    BackdropHit,
    BackdropMiss,
    Shadow,
}

/// `columns × rows` cards fill the screen, each casting a blurred drop
/// shadow whose colour the frame time moves: each frame blurs every shadow
/// again, as an animated elevation does, while nothing recomposes and the
/// shadows keep their size.
#[composable]
pub fn ShadowsScreen(columns: usize, rows: usize) {
    AnimatedCardGrid(columns, rows, CardEffect::Shadow);
}

#[composable]
pub(super) fn AnimatedCardGrid(columns: usize, rows: usize, effect: CardEffect) {
    let seconds = rememberFrameSeconds();
    Column(
        Modifier::empty().fill_max_width().weight(1.0).padding(16.0),
        ColumnSpec::new().vertical_arrangement(LinearArrangement::spaced_by(24.0)),
        move || {
            for row in 0..rows {
                Row(
                    Modifier::empty().fill_max_width().weight(1.0),
                    RowSpec::new().horizontal_arrangement(LinearArrangement::spaced_by(24.0)),
                    move || {
                        for column in 0..columns {
                            Card(row * columns + column, seconds, effect);
                        }
                    },
                );
            }
        },
    );
}

#[composable]
fn Card(index: usize, seconds: MutableState<f32>, effect: CardEffect) {
    let phase = f32::from(u16::try_from(index).unwrap_or(0)) * 0.7;
    let shape = RoundedCornerShape::uniform(12.0);
    let base = Modifier::empty().weight(1.0).fill_max_height();
    let styled = match effect {
        CardEffect::Blur => super::blurs::apply_blur(base, phase, seconds, shape),
        CardEffect::BlurShader => super::blurs::apply_blur_shader(base, phase, seconds, shape),
        CardEffect::BackdropHit => super::blurs::apply_backdrop_hit(base, shape),
        CardEffect::BackdropMiss => super::blurs::apply_backdrop_miss(base, phase, seconds, shape),
        CardEffect::Shadow => apply_shadow(base, phase, seconds, shape),
    };
    let fill = match effect {
        CardEffect::BackdropHit | CardEffect::BackdropMiss => Color(1.0, 1.0, 1.0, 0.25),
        CardEffect::Blur | CardEffect::BlurShader | CardEffect::Shadow => {
            PALETTE[index % PALETTE.len()]
        }
    };
    Box(
        styled.background(fill).rounded_corners(12.0),
        BoxSpec::default(),
        || {},
    );
}

fn apply_shadow(
    modifier: Modifier,
    phase: f32,
    seconds: MutableState<f32>,
    shape: RoundedCornerShape,
) -> Modifier {
    // Read in the shadow's block only: frames draw the shadow
    // again, nothing recomposes.
    modifier.drop_shadow(LayerShape::Rounded(shape), move |shadow| {
        let t = seconds.get();
        shadow.radius = 10.0;
        shadow.offset.y = 4.0;
        shadow.color = Color(0.0, 0.0, 0.0, 0.3 + 0.15 * (t * 2.0 + phase).sin());
    })
}
