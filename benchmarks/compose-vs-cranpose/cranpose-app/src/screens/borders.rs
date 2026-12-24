use cranpose::prelude::*;

use super::rememberFrameSeconds;

const LINE: Color = Color(0.45, 0.5, 0.6, 0.6);

/// `columns × rows` stacks of `depth` thin rounded borders, each inside the
/// one before, that slide sideways as a scrolled page of cards does: a frame
/// places every border again and nothing recomposes. The rects of the borders
/// fill the screen `depth` times, their lines a small part of it.
#[composable]
pub fn BordersScreen(columns: usize, rows: usize, depth: usize) {
    let seconds = rememberFrameSeconds();
    Column(
        Modifier::empty()
            .fill_max_width()
            .weight(1.0)
            .padding(16.0)
            // Read in the layer block only: frames move the layer.
            .graphics_layer_block(move |layer| {
                layer.translation_x = 8.0 * (seconds.get() * 2.0).sin();
            }),
        ColumnSpec::new().vertical_arrangement(LinearArrangement::spaced_by(4.0)),
        move || {
            for _ in 0..rows {
                Row(
                    Modifier::empty().fill_max_width().weight(1.0),
                    RowSpec::new().horizontal_arrangement(LinearArrangement::spaced_by(4.0)),
                    move || {
                        for _ in 0..columns {
                            Bordered(Modifier::empty().weight(1.0).fill_max_height(), depth);
                        }
                    },
                );
            }
        },
    );
}

#[composable]
fn Bordered(modifier: Modifier, depth: usize) {
    if depth == 0 {
        return;
    }
    Box(
        modifier
            .border(1.0, LINE, RoundedCornerShape::uniform(8.0))
            .padding(3.0),
        BoxSpec::default(),
        move || Bordered(Modifier::empty().fill_max_size(), depth - 1),
    );
}
