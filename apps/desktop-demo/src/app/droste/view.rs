// How the endless picture is seen: how deep, how much it is wound, and the
// ripple that runs over it. The wall itself is composed once; a change here
// only places its copies anew.

use cranpose_core::{mutableStateOf, remember, MutableState};

use super::{hours::Ripple, pose::Depth};

#[derive(Clone, Copy, PartialEq)]
pub(super) struct View {
    level: MutableState<i32>,
    within: MutableState<f32>,
    pub wind: MutableState<f32>,
    pub ripple: MutableState<Ripple>,
}

#[expect(non_snake_case, reason = "named after Compose's remember functions")]
#[track_caller]
pub(super) fn rememberView(start: Depth, wind: f32) -> View {
    remember(move || View {
        level: mutableStateOf(start.level),
        within: mutableStateOf(start.within),
        wind: mutableStateOf(wind),
        ripple: mutableStateOf(Ripple::NONE),
    })
    .with(|view| *view)
}

impl View {
    // The copy that fills the window or is about to leave it: changes once a
    // step.
    pub(super) fn level(self) -> i32 {
        self.level.get()
    }

    pub(super) fn within(self) -> f32 {
        self.within.get()
    }

    pub(super) fn depth(self) -> Depth {
        Depth {
            level: self.level.get_non_reactive(),
            within: self.within.get_non_reactive(),
        }
    }

    pub(super) fn go_to(self, depth: Depth) {
        if depth.level != self.level.get_non_reactive() {
            self.level.set(depth.level);
        }
        if depth.within.to_bits() != self.within.get_non_reactive().to_bits() {
            self.within.set(depth.within);
        }
    }
}
