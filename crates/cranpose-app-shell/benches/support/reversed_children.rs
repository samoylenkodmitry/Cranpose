// Each parent reverses its own set of keyed children at every step.

use std::{cell::Cell, rc::Rc};

use cranpose_core::{MutableState, rememberMutableStateOf, with_key};
use cranpose_macros::composable;
use cranpose_ui::{Box, BoxSpec, Modifier, Spacer};

#[composable]
pub(crate) fn ReversedChildrenRoot(handle: Rc<Cell<Option<MutableState<usize>>>>, parents: usize) {
    let step = rememberMutableStateOf(|| 0usize);
    handle.set(Some(step));
    let children = 2_048 / parents;
    for row in 0..parents {
        let first = row * children;
        Box(Modifier::empty(), BoxSpec::default(), move || {
            let reversed = step.get() % 2 == 1;
            for index in 0..children {
                let key = first
                    + if reversed {
                        children - 1 - index
                    } else {
                        index
                    };
                with_key(&key, || {
                    let _node = Spacer(Modifier::empty());
                });
            }
        });
    }
}
