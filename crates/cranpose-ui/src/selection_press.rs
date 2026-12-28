//! A tap beside selected text, which ends the selection.
//!
//! The app shell starts a [`SelectionPress`] at each press, before the press
//! reaches its targets. The selected text, its handles and its menu keep the
//! press for themselves. Any other press that lifts where it started ends the
//! selection. It ends after the release reached its targets, so a button can
//! still read what was selected. The focused text field keeps its selection
//! when a control took the tap, because the control may act on that text. It
//! also keeps it when a mouse clicks beside the field, as desktop fields do.

use std::rc::Rc;

use cranpose_foundation::PointerSource;
use cranpose_ui_graphics::Point;

use crate::{
    Modifier, PointerEvent, PointerEventKind,
    selection_container::{active_selection, clear_active_selection},
    text_field_focus::{dispatch_ime_set_selection, focused_editor_state},
};

// Travel that makes a press a scroll or a drag.
const TAP_SLOP: f32 = 12.0;

// Finds the selection that a press of a source may end. A text field and a
// selection container install theirs when an application first uses one, so an
// application without them does not carry it.
pub(crate) type HoldSelection = fn(PointerSource) -> Option<EndSelection>;

// Ends the selection, unless something changed it since the press began. The
// argument tells that a control took the tap. Returns whether it ended.
pub(crate) type EndSelection = Box<dyn FnOnce(bool) -> bool>;

pub(crate) fn hold_field_selection() {
    crate::thread_state::with(|state| {
        if state.hold_selection.get().is_none() {
            state.hold_selection.set(Some(held_in_field));
        }
    });
}

pub(crate) fn hold_container_selection() {
    crate::thread_state::with(|state| state.hold_selection.set(Some(held_in_container)));
}

fn held_in_container(source: PointerSource) -> Option<EndSelection> {
    let Some((container, selection)) = active_selection() else {
        return held_in_field(source);
    };
    let container = Rc::downgrade(&container);
    Some(Box::new(move |_| {
        let same = active_selection().is_some_and(|(now, shown)| {
            std::ptr::eq(Rc::as_ptr(&now), container.as_ptr()) && shown == selection
        });
        if same {
            clear_active_selection();
        }
        same
    }))
}

fn held_in_field(source: PointerSource) -> Option<EndSelection> {
    let field = source
        .is_touch_like()
        .then(focused_editor_state)
        .flatten()?;
    let (start, end) = (field.selection_start, field.selection_end);
    (start != end).then(|| -> EndSelection {
        Box::new(move |used| {
            let same = focused_editor_state()
                .is_some_and(|field| (field.selection_start, field.selection_end) == (start, end));
            same && !used && dispatch_ime_set_selection(end, end)
        })
    })
}

/// A press that began while text was selected.
pub struct SelectionPress {
    end: EndSelection,
    start: Point,
    used: bool,
}

impl SelectionPress {
    /// The press of `source` at `at` of the window, or `None` when no text is selected.
    /// Call it before the press reaches its targets.
    pub fn begin(at: Point, source: PointerSource) -> Option<Self> {
        let hold = crate::thread_state::with(|state| {
            state.selection_kept_press.set(false);
            state.hold_selection.get()
        })?;
        Some(Self {
            end: hold(source)?,
            start: at,
            used: false,
        })
    }

    /// Whether the pointer at `at` still rests where it pressed.
    pub fn rests_at(&self, at: Point) -> bool {
        (at.x - self.start.x).hypot(at.y - self.start.y) <= TAP_SLOP
    }

    /// Notes whether a control consumed `event` of the press.
    pub fn note(&mut self, event: &PointerEvent) {
        self.used |= event.is_consumed();
    }

    /// Ends the selection, unless the selected text, a handle or the menu took
    /// the press. Call it after the release reached its targets. Returns
    /// whether a selection ended.
    pub fn lift(self) -> bool {
        let kept = crate::thread_state::with(|state| state.selection_kept_press.get());
        !kept && (self.end)(self.used)
    }
}

// Keeps the press that runs from ending the selection.
pub(crate) fn keep_selection() {
    crate::thread_state::with(|state| state.selection_kept_press.set(true));
}

// Marks a part that belongs to the selection, such as its menu.
pub(crate) fn keeps_selection() -> Modifier {
    Modifier::empty().pointer_input((), |scope: crate::PointerInputScope| async move {
        scope
            .await_pointer_event_scope(|events| async move {
                loop {
                    if events.await_pointer_event().await.kind == PointerEventKind::Down {
                        keep_selection();
                    }
                }
            })
            .await;
    })
}
