// The opening: the wall falls into place, the legend writes itself and a
// selection runs over its first words, so that a letter takes their place. The
// first touch ends it, and a person who asked for less motion sees none.

use std::{cell::Cell, rc::Rc};

use cranpose_core::{mutableStateOf, remember, MutableState};
use cranpose_foundation::text::{TextFieldState, TextRange};
use cranpose_ui::{composable, FocusRequester};

use super::{focus::take_focus, gallery::Gallery, legend::FIRST_WORDS, pose::Depth, view::View};
use crate::app::ticking::Ticking;

// How deep the picture hangs once the opening ended, in steps.
const REST: f32 = -0.45;
// How far out the wall starts.
const START: f32 = -2.15;
// How long the wall hangs still at first, in seconds: the frame that takes the
// paintings in is longer than the others.
const HOLD_SECONDS: f32 = 0.25;
// How long the wall falls, and when the legend starts and ends its writing,
// in seconds.
const FALL_SECONDS: f32 = 3.8;
const WRITING: (f32, f32) = (1.2, 3.6);
// When the selection starts and ends its run, in seconds, and the letters it
// takes.
const SELECTING: (f32, f32) = (4.25, 4.8);
const SELECTED: &str = "Type over me.";

#[derive(Clone)]
pub(super) struct Opening {
    view: View,
    words: TextFieldState,
    // Gives the legend the keys.
    pub legend: FocusRequester,
    age: Rc<Cell<f32>>,
    playing: MutableState<bool>,
}

// How much motion the person asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Motion {
    Full,
    Reduced,
}

impl Motion {
    pub(super) fn current() -> Self {
        let options = cranpose_services::local_accessibility_options().current();
        if options.reduce_motion {
            Self::Reduced
        } else {
            Self::Full
        }
    }

    // The depth the wall hangs at first.
    pub(super) fn first_depth(self) -> Depth {
        Depth::at(match self {
            Self::Full => START,
            Self::Reduced => REST,
        })
    }

    // What the legend says at first.
    pub(super) fn first_words(self) -> &'static str {
        match self {
            Self::Full => "",
            Self::Reduced => FIRST_WORDS,
        }
    }
}

#[expect(non_snake_case, reason = "named after Compose's remember functions")]
#[track_caller]
pub(super) fn rememberOpening(view: View, words: TextFieldState, motion: Motion) -> Opening {
    remember(move || Opening {
        view,
        words,
        legend: FocusRequester::new(),
        age: Rc::new(Cell::new(-HOLD_SECONDS)),
        playing: mutableStateOf(motion == Motion::Full),
    })
    .with(Clone::clone)
}

impl Opening {
    // Leaves the wall where it hangs, with the legend written out.
    pub(super) fn end(&self) {
        if self.playing.get_non_reactive() {
            self.playing.set(false);
            self.write(1.0);
        }
    }

    fn advance(&self, seconds: f32) {
        let age = self.age.get() + seconds;
        self.age.set(age);
        let fallen = 1.0 - (1.0 - (age / FALL_SECONDS).clamp(0.0, 1.0)).powi(3);
        self.view.go_to(Depth::at(START + (REST - START) * fallen));
        self.write(share_of(WRITING, age));
        self.select(share_of(SELECTING, age));
        if age >= SELECTING.1 {
            self.playing.set(false);
        }
    }

    // Selects this share of the words that a letter is to replace. A field
    // shows its selection while it has the keys.
    fn select(&self, share: f32) {
        let end = share_of_letters(SELECTED, share);
        if end > 0 && end != self.words.selection().end {
            self.words.set_selection(TextRange::new(0, end));
            take_focus(&self.legend);
        }
    }

    // Whether the legend waits with its first words selected, so that the keys
    // which move the wall are of no use to it.
    pub(super) fn is_awaiting_words(&self) -> bool {
        self.words.selection() == TextRange::new(0, SELECTED.len())
            && self.words.with_text(|words| words == FIRST_WORDS)
    }

    // Shows this share of the legend's first words.
    fn write(&self, share: f32) {
        let shown = share_of_letters(FIRST_WORDS, share);
        if self.words.with_text(str::len) != shown {
            self.words
                .set_text(FIRST_WORDS.get(..shown).unwrap_or(FIRST_WORDS));
        }
    }
}

// Where the letters of `words` end that make up this share of it.
fn share_of_letters(words: &str, share: f32) -> usize {
    words
        .char_indices()
        .map(|(at, letter)| at + letter.len_utf8())
        .take_while(|end| *end as f32 <= share * words.len() as f32)
        .last()
        .unwrap_or(0)
}

fn share_of((from, to): (f32, f32), age: f32) -> f32 {
    ((age - from) / (to - from)).clamp(0.0, 1.0)
}

// Plays the opening from the moment the paintings hang until it ends.
#[composable(no_skip)]
pub(super) fn PlayOpening(opening: Opening, gallery: Gallery) {
    let plays = opening.playing.get() && gallery.is_complete();
    Ticking(plays, move |seconds| opening.advance(seconds));
}
