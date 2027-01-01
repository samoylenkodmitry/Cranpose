use std::rc::Rc;

use cranpose_core::{rememberMovableContentOf, rememberMutableStateOf};
use cranpose_macros::composable;
use cranpose_ui::{Box, BoxSpec, Modifier, Spacer};

use super::StepHandle;

// Both containers stay. Each spacer keeps its identity as its parent changes.
#[composable]
pub(super) fn MovableChildrenRoot(handle: Rc<StepHandle>) {
    let step = rememberMutableStateOf(|| 0usize);
    handle.set(Some(step));
    let children = rememberMovableContentOf(|| {
        for _ in 0..512 {
            let _id = Spacer(Modifier::empty());
        }
    });
    let side = step.get() % 2;
    for index in 0..2 {
        let children = children.clone();
        Box(Modifier::empty(), BoxSpec::default(), move || {
            if side == index {
                children.show();
            }
        });
    }
}
