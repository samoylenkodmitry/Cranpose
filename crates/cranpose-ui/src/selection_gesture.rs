//! Pointer, keyboard and menu gesture handling for
//! [`SelectionContainer`](crate::widgets::SelectionContainer).

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use cranpose_core::MutableState;
use cranpose_ui_graphics::{Point, Rect, WindowCoordinates};

use crate::{
    selection_container::{SelectionEdge, SelectionRegistrar, TextSelection, Unit},
    tap_counter::TapCounter,
    text_field_input::is_context_menu_key,
    text_menu_session::{
        TextMenuAction, TextMenuActions, TextMenuMutability, TextMenuPrivacy, TextMenuRequest,
        dismiss_text_menu, present_text_menu,
    },
    text_selection::{SelectionAnchor, SelectionGranularity, tap_selection_granularity},
    widgets::text_selection_menu::MenuPlace,
};

// Hold before a resting touch selects the word under it.
const LONG_PRESS_MS: u64 = 500;
// Travel before the hold ends that makes a touch a scroll rather than a
// long press.
const LONG_PRESS_SLOP: f32 = 12.0;

#[derive(Clone, Copy)]
struct Press {
    start: Point,
    touch: bool,
    unit: Option<Unit>,
    released_to_scroll: bool,
}

pub(crate) struct SelectionGesture {
    registrar: SelectionRegistrar,
    press: Cell<Option<Press>>,
    taps: TapCounter,
    pub(crate) custom_menu: Cell<bool>,
    frame_clock: cranpose_core::internal::FrameClock,
    long_press: RefCell<Option<cranpose_core::internal::FrameCallbackRegistration>>,
    long_press_start: Cell<Option<u64>>,
    menu: MutableState<Option<MenuPlace>>,
    direct_manipulation: MutableState<bool>,
    last_anchor: Cell<Option<SelectionEdge>>,
    window: Rc<Cell<WindowCoordinates>>,
}

impl SelectionGesture {
    pub(crate) fn new(
        registrar: SelectionRegistrar,
        frame_clock: cranpose_core::internal::FrameClock,
        menu: MutableState<Option<MenuPlace>>,
        direct_manipulation: MutableState<bool>,
    ) -> Self {
        Self {
            registrar,
            press: Cell::new(None),
            taps: TapCounter::default(),
            custom_menu: Cell::new(false),
            frame_clock,
            long_press: RefCell::new(None),
            long_press_start: Cell::new(None),
            menu,
            direct_manipulation,
            last_anchor: Cell::new(None),
            window: Rc::default(),
        }
    }

    pub(crate) fn window_sink(&self) -> Rc<Cell<WindowCoordinates>> {
        Rc::clone(&self.window)
    }

    fn window_point(&self, event: &crate::PointerEvent) -> Point {
        self.window.get().local_to_window.map_point(event.position)
    }

    fn is_active(&self) -> bool {
        self.registrar.is_active()
    }

    fn begin(&self, touch: bool) {
        self.registrar.activate();
        crate::text_field_focus::clear_focus();
        self.menu.set(None);
        dismiss_text_menu();
        if !touch {
            self.direct_manipulation.set(false);
        }
    }

    pub(crate) fn on_down(self: &Rc<Self>, event: &crate::PointerEvent) {
        let touch = event.source.is_touch_like();
        let point = self.window_point(event);
        let mut press = Press {
            start: point,
            touch,
            unit: None,
            released_to_scroll: false,
        };
        if touch {
            self.press.set(Some(press));
            self.arm_long_press();
            return;
        }
        crate::selection_press::keep_selection();
        self.begin(false);
        let clicked_edge = self.registrar.edge_at(point);
        if event.modifiers.is_some_and(|modifiers| modifiers.shift)
            && let Some(edge) = clicked_edge
            && let Some(anchor) = self.existing_anchor()
        {
            press.unit = Some(Unit {
                selectable: anchor.selectable,
                anchor: SelectionAnchor {
                    granularity: SelectionGranularity::Caret,
                    start: anchor.offset,
                    end: anchor.offset,
                },
            });
            let selection = (anchor != edge).then_some(TextSelection {
                anchor,
                focus: edge,
            });
            self.registrar.set_selection(selection);
            self.press.set(Some(press));
            return;
        }
        let uptime = event.uptime();
        let count = self.taps.count_at(uptime, point, event.source);
        self.taps.record(uptime, point, event.source, count);
        let granularity = tap_selection_granularity(count);
        press.unit = clicked_edge.and_then(|edge| self.registrar.unit_at(edge, granularity));
        let selection = press
            .unit
            .filter(|unit| unit.anchor.start < unit.anchor.end)
            .map(Unit::selection);
        self.last_anchor
            .set(selection.map(|sel| sel.anchor).or(clicked_edge));
        self.registrar.set_selection(selection);
        self.press.set(Some(press));
    }

    fn existing_anchor(&self) -> Option<SelectionEdge> {
        self.registrar
            .selection_non_reactive()
            .map(|selection| selection.anchor)
            .or_else(|| self.last_anchor.get())
            .filter(|edge| self.registrar.has_selectable(edge.selectable))
    }

    pub(crate) fn on_move(&self, event: &crate::PointerEvent) -> bool {
        let Some(mut press) = self.press.get() else {
            return false;
        };
        let point = self.window_point(event);
        let Some(unit) = press.unit else {
            if press.touch && !press.released_to_scroll {
                let moved = (point.x - press.start.x)
                    .abs()
                    .max((point.y - press.start.y).abs());
                if moved > LONG_PRESS_SLOP {
                    press.released_to_scroll = true;
                    self.press.set(Some(press));
                    self.cancel_long_press();
                }
            }
            return false;
        };
        if let Some(selection) = self
            .registrar
            .edge_at(point)
            .and_then(|edge| self.registrar.dragged(unit, edge))
        {
            self.last_anchor.set(Some(selection.anchor));
            self.registrar.set_selection(Some(selection));
        }
        true
    }

    pub(crate) fn owns_release(&self) -> bool {
        self.press.get().is_some_and(|press| press.unit.is_some())
            && self
                .registrar
                .selection_non_reactive()
                .is_some_and(|selection| selection.anchor != selection.focus)
    }

    pub(crate) fn on_up(&self) {
        self.cancel_long_press();
        let Some(press) = self.press.take() else {
            return;
        };
        if press.touch && press.unit.is_none() {
            if !press.released_to_scroll {
                self.begin(false);
                self.registrar.set_selection(None);
                self.last_anchor.set(None);
            }
            return;
        }
        let selected = self
            .registrar
            .selection_non_reactive()
            .is_some_and(|selection| selection.anchor != selection.focus);
        if press.touch && selected {
            self.direct_manipulation.set(true);
            self.menu.set(Some(MenuPlace::Text));
        }
    }

    pub(crate) fn on_cancel(&self) {
        self.cancel_long_press();
        self.press.set(None);
    }

    pub(crate) fn on_secondary_click(&self, event: &crate::PointerEvent) {
        self.begin(event.source.is_touch_like());
        if crate::text_input_session::text_editing_platform() == crate::TextEditingPlatform::MacOs
            && let Some(edge) = self.registrar.edge_at(self.window_point(event))
            && !self.registrar.holds(edge)
        {
            let word = self.registrar.unit_at(edge, SelectionGranularity::Word);
            self.registrar.set_selection(word.map(Unit::selection));
        }
        let anchor_rect = self.registrar.first_highlight_in_window().unwrap_or(Rect {
            x: event.global_position.x,
            y: event.global_position.y,
            width: 0.0,
            height: 0.0,
        });
        let request = self.menu_request(anchor_rect, Some(event.global_position));
        if !self.custom_menu.get() && present_text_menu(request) {
            self.menu.set(None);
        } else {
            self.menu.set(Some(MenuPlace::Click(event.global_position)));
        }
    }

    fn open_menu_from_keyboard(&self) {
        let anchor_rect = self
            .registrar
            .first_highlight_in_window()
            .unwrap_or_else(|| self.window.get().bounds());
        let request = self.menu_request(anchor_rect, None);
        if !self.custom_menu.get() && present_text_menu(request) {
            self.menu.set(None);
        } else {
            let at = Point::new(anchor_rect.x + anchor_rect.width * 0.5, anchor_rect.y);
            self.menu.set(Some(MenuPlace::Click(at)));
        }
    }

    fn menu_request(&self, anchor_rect: Rect, pointer_position: Option<Point>) -> TextMenuRequest {
        let mut actions = TextMenuActions::EMPTY;
        if self.registrar.first_highlight_in_window().is_some() {
            actions.insert(TextMenuAction::Copy);
        }
        if self.registrar.leaves_out() {
            actions.insert(TextMenuAction::SelectAll);
        }
        TextMenuRequest {
            anchor_rect,
            pointer_position,
            actions,
            mutability: TextMenuMutability::ReadOnly,
            privacy: TextMenuPrivacy::Plain,
        }
    }

    fn arm_long_press(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        let registration = self.frame_clock.with_frame_nanos(move |now| {
            if let Some(gesture) = weak.upgrade() {
                gesture.long_press_tick(now);
            }
        });
        *self.long_press.borrow_mut() = Some(registration);
        crate::request_render_invalidation();
    }

    fn cancel_long_press(&self) {
        self.long_press.borrow_mut().take();
        self.long_press_start.set(None);
    }

    fn long_press_tick(self: Rc<Self>, now: u64) {
        self.long_press.borrow_mut().take();
        let Some(mut press) = self.press.get() else {
            return;
        };
        if press.released_to_scroll || press.unit.is_some() {
            return;
        }
        let start = self.long_press_start.get().unwrap_or(now);
        self.long_press_start.set(Some(start));
        if now.saturating_sub(start) < LONG_PRESS_MS * 1_000_000 {
            self.arm_long_press();
            return;
        }
        crate::selection_press::keep_selection();
        self.begin(true);
        press.unit = self
            .registrar
            .edge_at(press.start)
            .and_then(|edge| self.registrar.unit_at(edge, SelectionGranularity::Word));
        self.press.set(Some(press));
        let selection = press.unit.map(Unit::selection);
        self.last_anchor.set(selection.map(|sel| sel.anchor));
        self.direct_manipulation.set(selection.is_some());
        self.registrar.set_selection(selection);
        crate::request_render_invalidation();
    }

    pub(crate) fn on_key(&self, event: &crate::KeyEvent) -> bool {
        if !event.is_key_down() || !self.is_active() {
            return false;
        }
        if is_context_menu_key(event) {
            self.open_menu_from_keyboard();
            return true;
        }
        let command =
            crate::text_input_session::text_editing_platform().is_command(event.modifiers());
        match event.key() {
            crate::Key::C if command => self.copy(),
            crate::Key::A if command => {
                self.registrar.select_all();
                true
            }
            crate::Key::Escape if self.menu.get_non_reactive().is_some() => {
                self.close_menu();
                dismiss_text_menu();
                true
            }
            crate::Key::Escape if self.registrar.selection_non_reactive().is_some() => {
                self.dismiss();
                true
            }
            _ => false,
        }
    }

    pub(crate) fn copy(&self) -> bool {
        let text = self.registrar.selected_text();
        if text.is_empty() {
            return false;
        }
        crate::clipboard_session::clipboard_write_text(&text);
        true
    }

    pub(crate) fn accepts(&self, selection: TextSelection) -> bool {
        self.is_active() && self.registrar.selection_non_reactive() == Some(selection)
    }

    pub(crate) fn dismiss(&self) {
        self.deactivate();
        dismiss_text_menu();
    }

    pub(crate) fn deactivate(&self) {
        self.on_cancel();
        self.registrar.set_selection(None);
        self.last_anchor.set(None);
        self.direct_manipulation.set(false);
        self.close_menu();
    }

    pub(crate) fn open_text_menu(&self) {
        self.menu.set(Some(MenuPlace::Text));
    }

    pub(crate) fn close_menu(&self) {
        self.menu.set(None);
    }
}
