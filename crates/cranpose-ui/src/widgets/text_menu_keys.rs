//! The keys of the text menu of a secondary click or of the keyboard. The focus
//! stays with the text, so the menu takes them before the text does.

use std::{ops::Range, rc::Rc};

use cranpose_core::MutableState;
use cranpose_foundation::PointerEventKind;

use super::text_selection_menu::{MenuState, TextMenuItem};
use crate::{Key, KeyEvent, KeyEventType, LayoutDirection, Modifier, PointerInputScope};

pub(super) struct MenuKeys {
    pub(super) items: Vec<TextMenuItem>,
    // The items of each page.
    pub(super) pages: Vec<Range<usize>>,
    pub(super) state: MenuState,
    pub(super) direction: LayoutDirection,
    pub(super) close: Rc<dyn Fn()>,
}

impl MenuKeys {
    // Whether the menu takes `event`: the arrows and Tab go from item to item,
    // and Enter chooses the marked one or closes the menu.
    pub(super) fn take(&self, event: &KeyEvent) -> bool {
        let modifiers = event.modifiers();
        if event.type_() != KeyEventType::KeyDown
            || modifiers.ctrl
            || modifiers.alt
            || modifiers.meta
        {
            return false;
        }
        let marked = self.state.marked.get_non_reactive();
        let marked = marked.filter(|at| *at < self.items.len());
        if let Some(at) = self.target(event.key(), modifiers.shift, marked) {
            self.mark(at);
            return true;
        }
        match (event.key(), marked) {
            (Key::Enter | Key::NumPadEnter | Key::Spacebar, Some(at)) => (self.items[at].action)(),
            (Key::Enter | Key::NumPadEnter, None) => (self.close)(),
            _ => return false,
        }
        true
    }

    // The item to which `key` goes from the item `marked`.
    fn target(&self, key: Key, shift: bool, marked: Option<usize>) -> Option<usize> {
        let last = self.items.len() - 1;
        let next = marked.map_or(0, |at| if at == last { 0 } else { at + 1 });
        let previous = marked.map_or(last, |at| at.checked_sub(1).unwrap_or(last));
        let (left, right) = if self.direction.is_rtl() {
            (next, previous)
        } else {
            (previous, next)
        };
        match key {
            Key::Tab if shift => Some(previous),
            Key::DirectionDown | Key::Tab => Some(next),
            Key::DirectionUp => Some(previous),
            Key::DirectionLeft => Some(left),
            Key::DirectionRight => Some(right),
            Key::MoveHome => Some(0),
            Key::MoveEnd => Some(last),
            _ => None,
        }
    }

    // Marks the item `at` and turns to its page.
    fn mark(&self, at: usize) {
        self.state.marked.set(Some(at));
        if let Some(page) = self.pages.iter().position(|page| page.contains(&at)) {
            self.state.page.set(page);
        }
    }
}

// Marks the item `at` while a mouse is over it.
pub(super) fn marked_under_mouse(at: usize, marked: MutableState<Option<usize>>) -> Modifier {
    Modifier::empty().pointer_input(at, move |scope: PointerInputScope| async move {
        scope
            .await_pointer_event_scope(|await_scope| async move {
                loop {
                    let event = await_scope.await_pointer_event().await;
                    match event.kind {
                        PointerEventKind::Enter if event.source.supports_hover() => {
                            marked.set(Some(at));
                        }
                        PointerEventKind::Exit if marked.get_non_reactive() == Some(at) => {
                            marked.set(None);
                        }
                        _ => {}
                    }
                }
            })
            .await;
    })
}
