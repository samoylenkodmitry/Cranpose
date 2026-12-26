// One thousand draw scopes each reading a distinct state updated in one
// snapshot apply, gating SnapshotStateObserver::handle_apply at O(N).

use std::{cell::RefCell, hint::black_box, rc::Rc};

use cranpose_core::{MutableState, mutableStateOf, remember};
use cranpose_macros::composable;
use cranpose_ui::{Box, BoxSpec, Modifier};

const STATES: usize = 1_000;
const SIDE: f32 = 2.0;

#[composable]
pub(crate) fn ObserverManyStatesRoot(handle: Rc<RefCell<Vec<MutableState<usize>>>>) {
    let states = remember(|| {
        Rc::new(
            (0..STATES)
                .map(|_| mutableStateOf(0usize))
                .collect::<Vec<_>>(),
        )
    })
    .with(Rc::clone);
    let mut slot = handle.borrow_mut();
    if slot.is_empty() {
        slot.extend_from_slice(&states);
    }
    drop(slot);
    Box(
        Modifier::empty().size_points(SIDE, SIDE),
        BoxSpec::default(),
        move || {
            for &state in states.iter() {
                Box(
                    Modifier::empty()
                        .size_points(SIDE, SIDE)
                        .draw_behind(move |_| {
                            let _ = black_box(state.get());
                        }),
                    BoxSpec::default(),
                    || {},
                );
            }
        },
    );
}
