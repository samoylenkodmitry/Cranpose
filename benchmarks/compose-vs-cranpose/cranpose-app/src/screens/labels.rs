use cranpose::prelude::*;

use super::text_style;

const INK: Color = Color::from_rgb_u8(0x11, 0x18, 0x27);
const MUTED: Color = Color::from_rgb_u8(0x6B, 0x72, 0x80);
const DIGITS: &[u8; 10] = b"0123456789";

// A grid of `rows × columns` short one-line `Text` composables whose values
// change on every frame, amplifying the short-label `write_glyphs` path hit by
// the gauntlet's tickers and progress labels.
#[composable]
pub fn LabelsScreen(rows: usize, columns: usize, cell: Modifier) {
    let frame = rememberMutableStateOf(|| 0u32);
    LaunchedEffect((), async move |scope| {
        let clock = scope.runtime().frame_clock();
        let mut index = 0u32;
        loop {
            clock.next_frame().await;
            index = index.wrapping_add(1);
            frame.set(index);
        }
    });
    let rows = rows.max(1);
    let columns = columns.max(1);
    Column(
        Modifier::empty().fill_max_width().weight(1.0).padding(6.0),
        ColumnSpec::default(),
        move || {
            let current = frame.get() as usize;
            for row in 0..rows {
                let cell = cell.clone();
                Row(
                    Modifier::empty().fill_max_width().weight(1.0),
                    RowSpec::default(),
                    move || {
                        for col in 0..columns {
                            let value = current
                                .wrapping_add(row.wrapping_mul(31))
                                .wrapping_add(col.wrapping_mul(7));
                            let color = if (row + col).is_multiple_of(2) {
                                INK
                            } else {
                                MUTED
                            };
                            Text(
                                label_text(value),
                                cell.clone(),
                                text_style(8.5, color, false),
                            );
                        }
                    },
                );
            }
        },
    );
}

fn label_text(value: usize) -> String {
    let n = value % 100_000;
    let bytes = [
        DIGITS[n / 10_000],
        DIGITS[(n / 1_000) % 10],
        DIGITS[(n / 100) % 10],
        b'.',
        DIGITS[(n / 10) % 10],
        DIGITS[n % 10],
    ];
    std::str::from_utf8(&bytes)
        .expect("ASCII digits and dot are valid UTF-8")
        .to_owned()
}
