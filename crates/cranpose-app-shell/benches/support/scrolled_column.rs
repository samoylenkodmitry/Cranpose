// A scrolled column of 2,048 rows that moves by a few pixels every frame: the
// window shows a few of them, and none changes.

use std::rc::Rc;

use cranpose_core::{MutableState, SideEffect, remember, rememberMutableStateOf};
use cranpose_macros::composable;
use cranpose_ui::{Color, Column, ColumnSpec, Modifier, ScrollState, Spacer};

use super::StepHandle;

const ROWS: usize = 2048;

#[composable]
pub(super) fn ScrolledColumnRoot(handle: Rc<StepHandle>) {
    let step = rememberMutableStateOf(|| 0usize);
    handle.set(Some(step));
    let scroll = remember(|| ScrollState::new(0.0)).with(|state| *state);
    FollowSteps(step, scroll);
    Rows(scroll);
}

// The one composable that a step composes again.
#[composable]
fn FollowSteps(step: MutableState<usize>, scroll: ScrollState) {
    let to = (step.get() % 64) as f32 * 3.0;
    SideEffect(move || scroll.scroll_to(to));
}

#[composable]
fn Rows(scroll: ScrollState) {
    Column(
        Modifier::empty()
            .fill_max_size()
            .vertical_scroll(scroll, false),
        ColumnSpec::default(),
        || {
            for row in 0..ROWS {
                let shade = (row % 7) as f32 / 7.0;
                let _row = Spacer(
                    Modifier::empty()
                        .fill_max_width()
                        .height(24.0)
                        .background(Color(shade, 0.4, 0.8, 1.0)),
                );
            }
        },
    );
}
