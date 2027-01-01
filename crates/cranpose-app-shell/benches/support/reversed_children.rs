// Keyed children of one parent that turn their order around at every step.

use std::{cell::Cell, rc::Rc};

use cranpose_core::{MutableState, rememberMutableStateOf, with_key};
use cranpose_macros::composable;
use cranpose_ui::{Box, BoxSpec, Modifier, Spacer};

const CHILDREN: usize = 2_048;

#[composable]
pub(crate) fn ReversedChildrenRoot(handle: Rc<Cell<Option<MutableState<usize>>>>) {
    let step = rememberMutableStateOf(|| 0usize);
    handle.set(Some(step));
    Box(Modifier::empty(), BoxSpec::default(), move || {
        let reversed = step.get() % 2 == 1;
        for index in 0..CHILDREN {
            let key = if reversed {
                CHILDREN - 1 - index
            } else {
                index
            };
            with_key(&key, || {
                let _node = Spacer(Modifier::empty());
            });
        }
    });
}
