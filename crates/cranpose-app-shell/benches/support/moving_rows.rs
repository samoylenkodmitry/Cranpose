use std::rc::Rc;

use cranpose_core::rememberMutableStateOf;
use cranpose_macros::composable;
use cranpose_ui::{Column, ColumnSpec, Modifier, Row, RowSpec, Spacer};

use super::StepHandle;

// Two bands scroll at different rates. Most ticks move 4,608 cells.
// Both bands move together every 64 ticks, for 7,680 moves in one pass.
#[composable]
pub(super) fn MovingRows(handle: Rc<StepHandle>) {
    let tick = rememberMutableStateOf(|| 0usize);
    handle.set(Some(tick));
    Column(Modifier::empty(), ColumnSpec::default(), move || {
        let frame = tick.get();
        for row in 0..120 {
            let step = if row < 72 { frame } else { frame / 64 };
            MovingRow(step.is_multiple_of(2));
        }
    });
}

#[composable]
fn MovingRow(leading: bool) {
    Row(Modifier::empty(), RowSpec::default(), move || {
        let _gap = Spacer(Modifier::empty().width(if leading { 8.0 } else { 4.0 }));
        for _ in 0..64 {
            let _cell = Spacer(Modifier::empty().size_points(4.0, 4.0));
        }
    });
}
