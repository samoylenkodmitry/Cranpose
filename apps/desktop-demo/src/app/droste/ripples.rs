// The gold ripple that a tapped tile sends over the wall.

use std::{cell::Cell, rc::Rc};

use cranpose_core::{mutableStateOf, remember, MutableState};
use cranpose_ui::{composable, Point};

use super::{hours::Ripple, painter::smooth, view::View};
use crate::app::ticking::Ticking;

// How long a ripple runs, in seconds, and how far, in widths of the wall.
const SECONDS: f32 = 1.5;
const REACH: f32 = 0.75;

#[derive(Clone)]
pub(super) struct Ripples {
    view: View,
    age: Rc<Cell<f32>>,
    running: MutableState<bool>,
}

#[expect(non_snake_case, reason = "named after Compose's remember functions")]
#[track_caller]
pub(super) fn rememberRipples(view: View) -> Ripples {
    remember(move || Ripples {
        view,
        age: Rc::default(),
        running: mutableStateOf(false),
    })
    .with(Clone::clone)
}

impl Ripples {
    // Starts a ripple at `from`, in shares of the wall.
    pub(super) fn start(&self, from: Point) {
        self.age.set(0.0);
        self.view.ripple.set(Ripple {
            from,
            reach: 0.0,
            strength: 1.0,
        });
        self.running.set(true);
    }

    pub(super) fn is_running(&self) -> bool {
        self.running.get()
    }

    fn advance(&self, seconds: f32) {
        let age = self.age.get() + seconds;
        self.age.set(age);
        if age >= SECONDS {
            self.view.ripple.set(Ripple::NONE);
            self.running.set(false);
            return;
        }
        let share = age / SECONDS;
        self.view.ripple.set(Ripple {
            reach: REACH * share * (1.6 - 0.6 * share),
            strength: 1.0 - smooth(0.45, 1.0, share),
            ..self.view.ripple.get_non_reactive()
        });
    }
}

// Runs the ripple while there is one.
#[composable(no_skip)]
pub(super) fn RunRipples(ripples: Ripples) {
    Ticking(ripples.is_running(), move |seconds| {
        ripples.advance(seconds);
    });
}
