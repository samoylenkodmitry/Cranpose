// The fall into the picture. Hands and keys push it, and it goes on until it
// has caught up with them.

use std::{cell::Cell, rc::Rc};

use cranpose_core::{mutableStateOf, remember, MutableState};
use cranpose_ui::composable;

use super::view::View;
use crate::app::ticking::Ticking;

// The time the fall takes to catch up with most of a push, in seconds.
const LAG: f32 = 0.11;
// What is left of a push when the fall stops, in steps: under a tenth of a
// pixel.
const AT_REST: f32 = 1.0e-4;

#[derive(Clone)]
pub(super) struct Fall {
    view: View,
    // How far the fall still has to go, in steps.
    left: Rc<Cell<f32>>,
    moving: MutableState<bool>,
    pushed: MutableState<bool>,
}

impl PartialEq for Fall {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.left, &other.left)
    }
}

#[expect(non_snake_case, reason = "named after Compose's remember functions")]
#[track_caller]
pub(super) fn rememberFall(view: View) -> Fall {
    remember(move || Fall {
        view,
        left: Rc::default(),
        moving: mutableStateOf(false),
        pushed: mutableStateOf(false),
    })
    .with(Clone::clone)
}

impl Fall {
    // Falls `steps` further in, or climbs out for less than none.
    pub(super) fn push(&self, steps: f32) {
        self.left.set(self.left.get() + steps);
        for state in [self.moving, self.pushed] {
            if !state.get_non_reactive() {
                state.set(true);
            }
        }
    }

    // Whether a person fell or climbed at least once.
    pub(super) fn was_pushed(&self) -> bool {
        self.pushed.get()
    }

    pub(super) fn is_moving(&self) -> bool {
        self.moving.get()
    }

    fn advance(&self, seconds: f32) {
        let left = self.left.get();
        let mut step = left * (1.0 - (-seconds / LAG).exp());
        if (left - step).abs() < AT_REST {
            step = left;
            self.moving.set(false);
        }
        self.left.set(left - step);
        self.view.go_to(self.view.depth().moved(step));
    }
}

// Moves the wall on while it falls.
#[composable(no_skip)]
pub(super) fn RunFall(fall: Fall) {
    Ticking(fall.is_moving(), move |seconds| fall.advance(seconds));
}
