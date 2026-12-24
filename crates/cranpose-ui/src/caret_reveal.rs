//! What brings the caret of the focused text field into view, clear of the
//! on-screen keyboard. A focus, a caret move and a change of the keyboard ask
//! for it, a scroll never does. The shell answers in the same frame, after its
//! layout pass: it scrolls the containers round the field, from the innermost
//! to the outermost. Where their content ends too early for that, the outermost
//! one that scrolls down gets room past its end as long as the keyboard shows.

use std::{cell::Cell, rc::Rc};

use cranpose_core::NodeId;
use cranpose_ui_graphics::Rect;

use crate::render_state::{AppContext, current_app_context, schedule_measure_repass};

/// The caret of the focused text field, asked into view.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CaretReveal {
    /// The caret in the coordinates of the field, as laid out last.
    pub caret: Rect,
    /// How much of the window the keyboard covers from the bottom up, in
    /// logical pixels.
    pub keyboard: f32,
}

/// Room past the end of a vertical scroll container whose end the keyboard
/// covers, so that its last content scrolls clear of the keyboard.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct KeyboardRoom {
    /// The node of the container.
    pub container: NodeId,
    /// What [`ScrollContainer::content`](crate::layout::ScrollContainer) says
    /// of the container.
    pub content: usize,
    /// The room in layout pixels.
    pub extent: f32,
}

#[derive(Default)]
pub(crate) struct CaretRevealState {
    asked: Cell<bool>,
    // How much of the window the keyboard covers, as the focused field knows it.
    keyboard: Cell<f32>,
    room: SharedKeyboardRoom,
}

// The room of an app context. A lazy list keeps a handle to it, so that a
// measure does not look for the context.
#[derive(Clone, Default)]
pub(crate) struct SharedKeyboardRoom(Rc<Cell<Option<KeyboardRoom>>>);

impl SharedKeyboardRoom {
    pub(crate) fn current() -> Self {
        current_app_context().map_or_default(|context| context.caret_reveal.room.clone())
    }

    pub(crate) fn get(&self) -> Option<KeyboardRoom> {
        self.0.get()
    }
}

#[expect(clippy::multiple_inherent_impl, reason = "one file per concern")]
impl AppContext {
    /// The caret of the focused text field where something asked for it since
    /// the last call.
    pub fn take_caret_reveal(&self) -> Option<CaretReveal> {
        if !self.caret_reveal.asked.replace(false) {
            return None;
        }
        Some(CaretReveal {
            caret: self.text_field_focus.focused_caret_rect()?,
            keyboard: self.covering_keyboard(),
        })
    }

    /// How much of the window the keyboard covers while a text field holds the
    /// focus, in logical pixels.
    pub fn covering_keyboard(&self) -> f32 {
        self.caret_reveal.keyboard.get()
    }

    /// Tells how much of the window the keyboard covers.
    pub fn set_covering_keyboard(&self, height: f32) {
        self.caret_reveal.keyboard.set(height);
    }

    /// The room that a container has past its end for the keyboard.
    pub fn keyboard_room(&self) -> Option<KeyboardRoom> {
        self.caret_reveal.room.get()
    }

    /// Gives a container room past its end for the keyboard, or takes it back,
    /// and asks the containers concerned to measure.
    pub fn set_keyboard_room(&self, room: Option<KeyboardRoom>) {
        let before = self.caret_reveal.room.0.replace(room);
        if before == room {
            return;
        }
        for room in [before, room].into_iter().flatten() {
            schedule_measure_repass(room.container);
        }
    }
}

pub(crate) fn ask_caret_reveal() {
    if let Some(context) = current_app_context() {
        context.caret_reveal.asked.set(true);
    }
}

// Asks for the caret where the focused field finds the keyboard `height` tall
// and did not know that.
pub(crate) fn find_keyboard(height: f32) {
    if let Some(context) = current_app_context()
        && context.caret_reveal.keyboard.replace(height) != height
    {
        context.caret_reveal.asked.set(true);
    }
}

// The room past the end of the container that scrolls `content`.
pub(crate) fn room_past_end(content: usize) -> f32 {
    current_app_context()
        .and_then(|context| context.keyboard_room())
        .filter(|room| room.content == content)
        .map_or(0.0, |room| room.extent)
}
