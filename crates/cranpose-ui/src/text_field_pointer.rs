//! The pointer input of a text field, after Compose. A mouse selects from its
//! press on. A finger leaves its drag to the scrollers until it has rested for
//! the long press time: then it selects by words. Its tap places the caret.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use cranpose_foundation::{
    PointerEvent, PointerEventKind, PointerSource,
    gesture_constants::LONG_PRESS_TIMEOUT_NANOS,
    nodes::input::prelude::{TapGesture, TapGestureEvent},
    text::{TextFieldLineLimits, TextFieldState, TextRange},
};
use cranpose_ui_graphics::Point;
use cranpose_ui_layout::Axis;

use crate::{
    modifier::{DragAfterLongPress, LongPress, OnDrag, RunningDragGesture},
    tap_counter::TapCounter,
    text::TextStyle,
    text_field_handler::{CaretGeometryRefs, field_menu_request},
    text_field_lines::FieldLines,
    text_field_modifier_node::{TextFieldRefs, request_pointer_focus},
    text_field_pan::PanTarget,
    text_input_session::{notify_text_input_focus_gained, without_keyboard},
    text_menu_session::{TextMenuPrivacy, dismiss_text_menu, present_text_menu},
    text_selection::{
        SelectionAnchor, SelectionGranularity, resolve_selection_tap_count,
        tap_selection_granularity,
    },
};

// What the composition of a field follows of the pointers on it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct FieldTouch {
    // The taps so far.
    pub(crate) taps: u32,
    // Where in the window the finger is that selects after its long press.
    pub(crate) selecting: Option<Point>,
    // The clicks of a secondary button (or keyboard menu key) so far.
    pub(crate) clicks: u32,
    // Where in the window the last of them was.
    pub(crate) clicked: Point,
    // Explicit requests to dismiss any open in-tree menu.
    pub(crate) dismissals: u32,
}

// The gesture on a field, kept while the field builds its handler anew.
#[derive(Default)]
pub(crate) struct FieldGesture {
    // What the press selected whose drag selects.
    anchor: Cell<Option<SelectionAnchor>>,
    presses: TapCounter,
    tap: Cell<TapGesture>,
    // Where in the field the finger went down.
    down: Cell<Point>,
    // Both are made for the first finger that needs them.
    hold: RefCell<Option<Rc<LongPress>>>,
    pan: RefCell<Option<(Axis, Rc<RunningDragGesture>)>>,
}

pub(crate) struct FieldPointer {
    pub(crate) state: TextFieldState,
    pub(crate) refs: TextFieldRefs,
    pub(crate) line_limits: TextFieldLineLimits,
    pub(crate) style: TextStyle,
    pub(crate) modal_depth: usize,
}

impl FieldPointer {
    pub(crate) fn handler(self) -> Rc<dyn Fn(PointerEvent)> {
        let pointer = Rc::new(self);
        if let Some(hold) = &*pointer.refs.gesture.hold.borrow() {
            hold.set_on_drag(Self::on_hold(&pointer));
        }
        Rc::new(move |event| Self::handle(&pointer, &event))
    }

    fn handle(pointer: &Rc<Self>, event: &PointerEvent) {
        let gesture = &pointer.refs.gesture;
        let tapped = gesture.ends_tap(event);
        pointer.feed_hold(event);
        match event.kind {
            PointerEventKind::Down => {
                crate::selection_press::keep_selection();
                if event.source.is_touch_like() && !pointer.repeats_tap(event) {
                    gesture.anchor.set(None);
                    gesture.down.set(event.position);
                    Self::rest(pointer, event);
                } else {
                    gesture.anchor.set(Some(pointer.press(event)));
                    event.consume();
                }
            }
            PointerEventKind::Move => {
                if let Some(anchor) = gesture.anchor.get()
                    && *pointer.refs.is_focused.borrow()
                {
                    pointer.extend(anchor, event.position);
                    event.consume();
                }
            }
            PointerEventKind::Up if tapped => {
                if gesture.anchor.take().is_none() {
                    pointer.press(event);
                }
                pointer.refs.touch.update(|touch| {
                    touch.taps = touch.taps.wrapping_add(1);
                });
                event.consume();
            }
            PointerEventKind::ButtonDown(_)
                if event.is_secondary_click() && !event.is_consumed() =>
            {
                pointer.click_secondary(event);
                event.consume();
            }
            // The long press that takes the press for the field cancels it for
            // all that follow it, the field too.
            PointerEventKind::Up | PointerEventKind::Cancel if !gesture.holds() => {
                gesture.anchor.set(None);
            }
            _ => {}
        }
        pointer.feed_pan(event);
    }

    // Whether the press of `event` follows a tap at the same place within the
    // time of a double tap.
    fn repeats_tap(&self, event: &PointerEvent) -> bool {
        self.refs
            .gesture
            .presses
            .count_at(event.uptime(), event.position, event.source)
            > 1
    }

    // Takes the focus and selects what the press of `event` asks for: Shift+Click
    // extends from the existing selection anchor; otherwise the first press places
    // the caret, and rapid presses escalate through word, line and paragraph.
    fn press(&self, event: &PointerEvent) -> SelectionAnchor {
        self.focus(event.source);
        dismiss_text_menu();
        let presses = &self.refs.gesture.presses;
        let uptime = event.uptime();
        let pos = self.offset_at(event.position);
        if event.modifiers.is_some_and(|modifiers| modifiers.shift) {
            let anchor = self.state.selection().start;
            presses.record(uptime, event.position, event.source, 1);
            self.state.set_selection(TextRange::new(anchor, pos));
            return SelectionAnchor {
                granularity: SelectionGranularity::Caret,
                start: anchor,
                end: anchor,
            };
        }
        let count = resolve_selection_tap_count(
            presses.count_at(uptime, event.position, event.source),
            presses.last_count(),
            self.selection_holds(pos),
            presses.in_place(event.position),
        );
        presses.record(uptime, event.position, event.source, count);
        self.select(pos, tap_selection_granularity(count))
    }

    fn focus(&self, source: PointerSource) {
        self.refs.direct_manipulation.set(source.is_touch_like());
        request_pointer_focus(
            self.state,
            &self.refs,
            self.line_limits,
            &self.style,
            self.modal_depth,
        );
        self.redraw();
    }

    // Selects the unit of `granularity` at `pos`.
    fn select(&self, pos: usize, granularity: SelectionGranularity) -> SelectionAnchor {
        let anchor = self
            .state
            .with_text(|text| SelectionAnchor::at(text, pos, granularity));
        self.state.edit(|buffer| match granularity {
            SelectionGranularity::Caret => buffer.place_cursor_before_char(pos),
            _ => buffer.select(TextRange::new(anchor.start, anchor.end)),
        });
        anchor
    }

    // Preserves a non-collapsed selection if the click falls inside it;
    // otherwise selects the word under the cursor on macOS or places the caret
    // on standard platforms, then offers the request to the platform menu hook
    // before falling back to Cranpose's floating menu.
    fn click_secondary(&self, event: &PointerEvent) {
        self.focus(event.source);
        let pos = self.offset_at(event.position);
        if !self.selection_holds(pos) {
            let granularity = if crate::text_input_session::text_editing_platform()
                == crate::TextEditingPlatform::MacOs
                && self.has_text_at(event.position)
            {
                SelectionGranularity::Word
            } else {
                SelectionGranularity::Caret
            };
            self.select(pos, granularity);
        }
        let geometry = CaretGeometryRefs {
            window: Rc::clone(&self.refs.window),
            content_origin: Rc::clone(&self.refs.content_origin),
            pan: Rc::clone(&self.refs.pan),
            wrap_width: Rc::clone(&self.refs.wrap_width),
            presentation: Rc::clone(&self.refs.presentation),
            caret_geometry_cache: Rc::clone(&self.refs.caret_geometry_cache),
            style: self.style.clone(),
        };
        let privacy = if self.refs.is_secure() {
            TextMenuPrivacy::Secure
        } else {
            TextMenuPrivacy::Plain
        };
        let request =
            field_menu_request(self.state, &geometry, privacy, Some(event.global_position));
        if present_text_menu(request) {
            self.refs.touch.update(|touch| {
                touch.dismissals = touch.dismissals.wrapping_add(1);
            });
        } else {
            self.refs.touch.update(|touch| {
                touch.clicks = touch.clicks.wrapping_add(1);
                touch.clicked = event.global_position;
            });
        }
    }

    // Extends the selection of `anchor` to the pointer at `position`. A finger
    // that went down past the end of a line leaves the caret there until it
    // reaches a word.
    fn extend(&self, anchor: SelectionAnchor, position: Point) {
        let pos = self.offset_at(position);
        let caret_rests = anchor.start == anchor.end && anchor.start == pos;
        let selection = if caret_rests {
            TextRange::new(pos, pos)
        } else {
            self.state.with_text(|text| anchor.dragged_to(text, pos))
        };
        self.state.set_selection(selection);
        crate::request_render_invalidation();
    }

    // The place of `position`, a point of the field, in its text laid out.
    fn text_point(&self, position: Point) -> Point {
        let content = self.refs.content_origin.borrow().origin();
        let pan = self.refs.pan.offset();
        Point {
            x: (position.x - content.x + pan.x).max(0.0),
            y: (position.y - content.y + pan.y).max(0.0),
        }
    }

    // The offset in the text under `position`: the hit on the shown text,
    // mapped back to the text.
    fn offset_at(&self, position: Point) -> usize {
        let at = self.text_point(position);
        let presentation = self.refs.presentation.get(self.state);
        presentation.to_source(crate::text::offset_for_position_wrapped(
            presentation.text(),
            &self.style,
            self.refs.wrap_width.get(),
            at.x,
            at.y,
        ))
    }

    fn redraw(&self) {
        if let Some(node) = self.refs.node_id.get() {
            crate::schedule_draw_repass(node);
        }
        crate::request_render_invalidation();
    }

    // Begins to wait for the long press of the finger that went down.
    fn rest(pointer: &Rc<Self>, event: &PointerEvent) {
        let hold = Rc::clone(
            pointer
                .refs
                .gesture
                .hold
                .borrow_mut()
                .get_or_insert_with(|| {
                    let on_hold = Self::on_hold(pointer);
                    Rc::new(LongPress::new(LONG_PRESS_TIMEOUT_NANOS, on_hold))
                }),
        );
        hold.set_node(pointer.refs.focus_node.get());
        LongPress::on_event(&hold, event);
    }

    // Gives the long press the events after the one that began it.
    fn feed_hold(&self, event: &PointerEvent) {
        if event.kind == PointerEventKind::Down {
            return;
        }
        let hold = self.refs.gesture.hold.borrow().clone();
        if let Some(hold) = hold {
            LongPress::on_event(&hold, event);
        }
    }

    // The steps of a long press on the field of `pointer`.
    fn on_hold(pointer: &Rc<Self>) -> OnDrag {
        let pointer = Rc::downgrade(pointer);
        Rc::new(move |step| {
            let Some(pointer) = pointer.upgrade() else {
                return;
            };
            let at = match step {
                // The keyboard waits for the end: it may move the text under the
                // finger, and a browser opens it for the lift of a finger alone.
                DragAfterLongPress::Start(at) => {
                    without_keyboard(|| pointer.select_held());
                    Some(at)
                }
                DragAfterLongPress::Drag(at) => Some(at),
                DragAfterLongPress::End(_) => {
                    if *pointer.refs.is_focused.borrow() {
                        notify_text_input_focus_gained();
                    }
                    None
                }
                DragAfterLongPress::Cancel => None,
            };
            pointer.refs.touch.update(|touch| touch.selecting = at);
        })
    }

    fn select_held(&self) {
        self.focus(PointerSource::Touch);
        let anchor = self.select_word_at(self.refs.gesture.down.get());
        self.refs.gesture.anchor.set(Some(SelectionAnchor {
            granularity: SelectionGranularity::Word,
            ..anchor
        }));
    }

    // Selects the word at `position`, or places the caret at the end of its line
    // where no text is there.
    fn select_word_at(&self, position: Point) -> SelectionAnchor {
        let granularity = if self.has_text_at(position) {
            SelectionGranularity::Word
        } else {
            SelectionGranularity::Caret
        };
        self.select(self.offset_at(position), granularity)
    }

    // Whether the offset `pos` of the text is in a selection of more than a caret.
    fn selection_holds(&self, pos: usize) -> bool {
        let selection = self.state.selection();
        !selection.collapsed() && pos >= selection.min() && pos <= selection.max()
    }

    fn has_text_at(&self, position: Point) -> bool {
        let at = self.text_point(position);
        let presentation = self.refs.presentation.get(self.state);
        let wrap_width = self.refs.wrap_width.get();
        FieldLines::of(&presentation.shown, &self.style, wrap_width).cover(at)
    }

    // Moves the text that is longer than its field with a finger or a wheel.
    fn feed_pan(&self, event: &PointerEvent) {
        let starts = matches!(
            event.kind,
            PointerEventKind::Down | PointerEventKind::Scroll
        ) && self.refs.pan.can_scroll();
        let axis = if self.line_limits.is_single_line() {
            Axis::Horizontal
        } else {
            Axis::Vertical
        };
        let held = self.refs.gesture.pan.borrow().clone();
        let running = match held {
            Some((built_for, gesture)) if built_for == axis => Some(gesture),
            _ => starts.then(|| self.new_pan(axis)),
        };
        if running.is_some_and(|gesture| gesture.takes(event)) {
            event.consume();
        }
    }

    // Makes the gesture that moves the text along `axis` and keeps it.
    fn new_pan(&self, axis: Axis) -> Rc<RunningDragGesture> {
        let target = PanTarget {
            pan: Rc::clone(&self.refs.pan),
            field: Rc::clone(&self.refs.node_id),
        };
        let gesture = Rc::new(RunningDragGesture::of_node(
            Rc::clone(&self.refs.focus_node),
            axis,
            Rc::new(target),
        ));
        *self.refs.gesture.pan.borrow_mut() = Some((axis, Rc::clone(&gesture)));
        gesture
    }
}

impl FieldGesture {
    // Whether `event` ends the tap of a finger. A press that a scroller takes or
    // that moves past the touch slop is none.
    fn ends_tap(&self, event: &PointerEvent) -> bool {
        if event.kind == PointerEventKind::Down && !event.source.is_touch_like() {
            self.tap.take();
            return false;
        }
        let mut tap = self.tap.get();
        let step = tap.handle_event(event);
        self.tap.set(tap);
        matches!(step, TapGestureEvent::Tapped(_)) && !self.holds()
    }

    // Whether a long press on the field has not ended.
    fn holds(&self) -> bool {
        self.hold.borrow().as_ref().is_some_and(|hold| hold.drags())
    }
}
