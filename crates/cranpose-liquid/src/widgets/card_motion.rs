// How a card over the screen comes and goes with its caller's `presented`.

use cranpose_animation::{AnimationType, animate_float_as_state_with_initial};
use cranpose_core::{SideEffect, State, derivedStateOf, rememberMutableStateOf};
use cranpose_macros::composable;

// How much of a card is there.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct CardMotion {
    // The share of the way in that the card went.
    pub(super) shown: State<f32>,
    // Whether the card is on its way out. It takes no input then.
    pub(super) closing: bool,
}

// Where a card goes, with its motion on the way.
pub(super) enum CardGoal {
    Shown(AnimationType),
    Gone(AnimationType),
}

// The motion of a card, `None` while there is no card. The card stays until it
// went all the way out.
#[composable(no_skip)]
pub(super) fn rememberCardMotion(goal: CardGoal) -> Option<CardMotion> {
    let there = rememberMutableStateOf(|| false);
    let (presented, target, spring) = match goal {
        CardGoal::Shown(spring) => (true, 1.0, spring),
        CardGoal::Gone(spring) => (false, 0.0, spring),
    };
    let shown = animate_float_as_state_with_initial(0.0, target, spring, "liquid-card");
    let gone = derivedStateOf(move || shown.get() <= 0.0).get();
    SideEffect(move || {
        if presented {
            there.set(true);
        } else if gone {
            there.set(false);
        }
    });
    (presented || there.get()).then_some(CardMotion {
        shown,
        closing: !presented,
    })
}
