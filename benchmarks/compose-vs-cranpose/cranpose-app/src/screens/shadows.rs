use cranpose::prelude::*;

use super::rememberFrameSeconds;
use crate::data::PALETTE;

/// `columns × rows` cards fill the screen, each casting a blurred drop
/// shadow whose colour the frame time moves: each frame blurs every shadow
/// again, as an animated elevation does, while nothing recomposes and the
/// shadows keep their size.
#[composable]
pub fn ShadowsScreen(columns: usize, rows: usize) {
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
                            Card(row * columns + column, seconds);
                        }
                    },
                );
            }
        },
    );
}

#[composable]
fn Card(index: usize, seconds: MutableState<f32>) {
    let phase = index as f32 * 0.7;
    let shape = RoundedCornerShape::uniform(12.0);
    Box(
        Modifier::empty()
            .weight(1.0)
            .fill_max_height()
            // Read in the shadow's block only: frames draw the shadow
            // again, nothing recomposes.
            .drop_shadow(LayerShape::Rounded(shape), move |shadow| {
                let t = seconds.get();
                shadow.radius = 10.0;
                shadow.offset.y = 4.0;
                shadow.color = Color(0.0, 0.0, 0.0, 0.3 + 0.15 * (t * 2.0 + phase).sin());
            })
            .background(PALETTE[index % PALETTE.len()])
            .rounded_corners(12.0),
        BoxSpec::default(),
        || {},
    );
}
