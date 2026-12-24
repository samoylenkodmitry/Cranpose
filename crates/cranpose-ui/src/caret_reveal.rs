//! What brings the caret of the focused text field into view, clear of the
//! on-screen keyboard. A focus, a caret move and a change of the keyboard ask
//! for it, a scroll never does. The shell answers in the same frame, after its
//! layout pass: it scrolls the containers round the field, from the innermost
//! to the outermost. Where their content ends too early for that, the outermost
//! one that scrolls down gets room past its end as long as the keyboard shows.
//!
//! The shell has this code from the field that asks, so that an app without a
//! field does not carry it.

mod caret_sight;

use std::{cell::Cell, rc::Rc};

use caret_sight::CaretSight;
use cranpose_core::NodeId;
use cranpose_ui_graphics::Rect;

use crate::{
    layout::{ScrollPath, scroll_path_from_applier},
    render_state::{AppContext, current_app_context, schedule_measure_repass},
    scroll_reveal::{RevealHost, scroll_while_nearer},
    text_field_focus::focused_field_node,
};

/// Brings the caret of the focused text field into view.
pub type RevealCaret = fn(&mut dyn RevealHost);

// Room past the end of a vertical scroll container whose end the keyboard
// covers, so that its last content scrolls clear of the keyboard.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct KeyboardRoom {
    pub(crate) container: NodeId,
    // What `ScrollContainer::content` says of the container.
    pub(crate) content: usize,
    // The room in layout pixels.
    pub(crate) extent: f32,
}

#[derive(Default)]
pub(crate) struct CaretRevealState {
    // Answers a wish. `None` until a field has one.
    reveal: Cell<Option<RevealCaret>>,
    asked: Cell<bool>,
    // How much of the window the keyboard covers, as the focused field knows it.
    keyboard: Cell<f32>,
    room: SharedKeyboardRoom,
}

impl CaretRevealState {
    fn ask(&self) {
        self.reveal.set(Some(reveal_caret));
        self.asked.set(true);
    }

    // Gives a container room past its end, or takes it back, and lays out the
    // containers concerned.
    fn give_room(&self, host: &mut dyn RevealHost, room: Option<KeyboardRoom>) {
        let before = self.room.0.replace(room);
        if before == room {
            return;
        }
        for room in [before, room].into_iter().flatten() {
            schedule_measure_repass(room.container);
        }
        host.lay_out();
    }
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
    /// What brings the caret of the focused text field into view, where a field
    /// asked for that or the keyboard covers a part of the window.
    pub fn due_caret_reveal(&self) -> Option<RevealCaret> {
        let state = &self.caret_reveal;
        state.reveal.get().filter(|_| {
            state.asked.get() || state.keyboard.get() > 0.0 || state.room.get().is_some()
        })
    }
}

pub(crate) fn ask_caret_reveal() {
    if let Some(context) = current_app_context() {
        context.caret_reveal.ask();
    }
}

// Asks for the caret where the focused field finds the keyboard `height` tall
// and did not know that.
pub(crate) fn find_keyboard(height: f32) {
    if let Some(context) = current_app_context()
        && context.caret_reveal.keyboard.replace(height) != height
    {
        context.caret_reveal.ask();
    }
}

// The room past the end of the container that scrolls `content`.
pub(crate) fn room_past_end(content: usize) -> f32 {
    current_app_context()
        .and_then(|context| context.caret_reveal.room.get())
        .filter(|room| room.content == content)
        .map_or(0.0, |room| room.extent)
}

fn reveal_caret(host: &mut dyn RevealHost) {
    let Some(context) = current_app_context() else {
        return;
    };
    let state = &context.caret_reveal;
    if state.keyboard.get() > 0.0 && !context.has_focused_field() {
        state.keyboard.set(0.0);
    }
    if state.keyboard.get() <= 0.0 {
        state.give_room(host, None);
    }
    if state.asked.replace(false)
        && let Some(field) = focused_field_node()
        && let Some(caret) = context.text_field_focus.focused_caret_rect()
    {
        let wish = Wish {
            field,
            caret,
            keyboard: state.keyboard.get(),
        };
        for window in 0..host.window_count() {
            wish.reveal_in(host, window, state);
        }
    }
}

// The caret of the focused field, asked into view.
#[derive(Clone, Copy)]
struct Wish {
    field: NodeId,
    // The caret in the coordinates of the field, as laid out last.
    caret: Rect,
    // How much of the window the keyboard covers from the bottom up.
    keyboard: f32,
}

impl Wish {
    fn reveal_in(self, host: &mut dyn RevealHost, window: usize, state: &CaretRevealState) {
        let count = self
            .scroll_path(host, window)
            .map_or(0, |(path, _)| path.containers.len());
        for nth in 0..count {
            self.scroll(host, window, nth);
        }
        if self.keyboard > 0.0 {
            self.make_room(host, window, state, count);
        }
    }

    // The scroll containers round the field, and the top of the keyboard.
    fn scroll_path(self, host: &dyn RevealHost, window: usize) -> Option<(ScrollPath, f32)> {
        let (root, height) = host.window(window)?;
        let path = scroll_path_from_applier(&host.applier(), root, self.field)
            .ok()
            .flatten()?;
        Some((path, height - self.keyboard))
    }

    fn sight(self, host: &dyn RevealHost, window: usize, nth: usize) -> Option<CaretSight> {
        let (path, keyboard_top) = self.scroll_path(host, window)?;
        CaretSight::new(path, nth, self.caret, keyboard_top)
    }

    fn scroll(self, host: &mut dyn RevealHost, window: usize, nth: usize) {
        scroll_while_nearer(host, |host| self.sight(host, window, nth)?.scroll_request());
    }

    // Gives the outermost container that scrolls down room past its end, as
    // much as the keyboard covers of it, where the caret stays hidden without.
    fn make_room(
        self,
        host: &mut dyn RevealHost,
        window: usize,
        state: &CaretRevealState,
        count: usize,
    ) {
        for nth in (0..count).rev() {
            let Some(sight) = self.sight(host, window, nth) else {
                return;
            };
            let Some(room) = sight.keyboard_room() else {
                continue;
            };
            let has_room = state
                .room
                .get()
                .is_some_and(|given| given.content == room.content);
            if has_room || sight.is_hidden() {
                state.give_room(host, Some(room));
                self.scroll(host, window, nth);
            }
            return;
        }
    }
}
