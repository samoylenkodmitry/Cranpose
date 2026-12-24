//! Brings the caret of the focused text field into view after a layout pass.

use cranpose_core::NodeId;
use cranpose_foundation::{BringIntoViewSpec, ScrollAxisRange};
use cranpose_render_common::Renderer;
use cranpose_ui::{
    CaretReveal, KeyboardRoom,
    layout::{ScrollContainer, ScrollPath, scroll_path_from_applier},
    text_field_focus::focused_field_node,
};
use cranpose_ui_graphics::{Point, Rect};

use super::{ScrollRequest, axis_delta};
use crate::AppShell;

// The room between the caret and the edge that hid it.
const CARET_MARGIN: f32 = 12.0;
// A distance that is worth no scroll.
const AT_REST: f32 = 0.5;

#[expect(clippy::multiple_inherent_impl, reason = "one file per shell concern")]
impl<R: Renderer> AppShell<R>
where
    R::Error: std::fmt::Debug,
{
    pub(crate) fn reveal_caret(&mut self) {
        let context = &self.app.app_context;
        if context.covering_keyboard() > 0.0 && !context.has_focused_field() {
            context.set_covering_keyboard(0.0);
        }
        if context.keyboard_room().is_some() && context.covering_keyboard() <= 0.0 {
            self.give_keyboard_room(None);
        }
        if let Some(wish) = self.app.app_context.take_caret_reveal() {
            self.reveal_wished_caret(wish);
        }
    }

    // Out of line: few frames hold a wish.
    #[inline(never)]
    fn reveal_wished_caret(&mut self, wish: CaretReveal) {
        let Some(field) = focused_field_node() else {
            return;
        };
        for window in 0..self.surfaces.len() {
            let count = self
                .scroll_path(window, field)
                .map_or(0, |path| path.containers.len());
            for nth in 0..count {
                self.scroll_to_caret(window, field, wish, nth);
            }
            if wish.keyboard > 0.0 {
                self.make_room_for_caret(window, field, wish, count);
            }
        }
    }

    fn scroll_path(&self, window: usize, field: NodeId) -> Option<ScrollPath> {
        let root = self.surfaces[window].root_node(&self.app)?;
        scroll_path_from_applier(&self.app.composition.applier_handle(), root, field)
            .ok()
            .flatten()
    }

    fn caret_sight(
        &self,
        window: usize,
        field: NodeId,
        wish: CaretReveal,
        nth: usize,
    ) -> Option<CaretSight> {
        let keyboard_top = self.surfaces[window].viewport.1 - wish.keyboard;
        CaretSight::new(
            self.scroll_path(window, field)?,
            nth,
            wish.caret,
            keyboard_top,
        )
    }

    fn scroll_to_caret(&mut self, window: usize, field: NodeId, wish: CaretReveal, nth: usize) {
        self.scroll_while_nearer(|shell| {
            shell
                .caret_sight(window, field, wish, nth)?
                .scroll_request()
        });
    }

    // Gives the outermost container that scrolls down room past its end, as
    // much as the keyboard covers of it, where the caret stays hidden without.
    fn make_room_for_caret(
        &mut self,
        window: usize,
        field: NodeId,
        wish: CaretReveal,
        count: usize,
    ) {
        for nth in (0..count).rev() {
            let Some(sight) = self.caret_sight(window, field, wish, nth) else {
                return;
            };
            let Some(room) = sight.keyboard_room() else {
                continue;
            };
            let context = &self.app.app_context;
            let has_room = context
                .keyboard_room()
                .is_some_and(|given| given.content == room.content);
            if has_room || sight.is_hidden() {
                self.give_keyboard_room(Some(room));
                self.scroll_to_caret(window, field, wish, nth);
            }
            return;
        }
    }

    fn give_keyboard_room(&mut self, room: Option<KeyboardRoom>) {
        self.app.app_context.set_keyboard_room(room);
        self.app.request_layout_pass();
        self.run_layout_phase_in_context();
    }
}

// The caret as one scroll container sees it, both in the layout coordinates
// of that container.
struct CaretSight {
    container: ScrollContainer,
    caret: Rect,
    keyboard_top: f32,
}

impl CaretSight {
    fn new(path: ScrollPath, nth: usize, caret: Rect, keyboard_top: f32) -> Option<Self> {
        let field = path.target;
        let container = path.containers.into_iter().nth(nth)?;
        // The caret may lie past the field, which scrolls its text to show it.
        let caret = caret
            .translate(field.bounds.x, field.bounds.y)
            .intersect(field.bounds)
            .unwrap_or(field.bounds);
        let shown = field.to_window.bounds_for_rect(caret);
        let to_layout = container.place.to_window.inverse()?;
        let keyboard_top = to_layout
            .map_point(Point::new(shown.x + shown.width * 0.5, keyboard_top))
            .y;
        Some(Self {
            caret: to_layout.bounds_for_rect(shown),
            container,
            keyboard_top,
        })
    }

    fn is_hidden(&self) -> bool {
        self.caret.y + self.caret.height > self.keyboard_top + AT_REST
    }

    // How much of the container the keyboard covers, without the padding at
    // the end of its content.
    fn covered(&self, range: ScrollAxisRange) -> f32 {
        let bounds = self.container.place.bounds;
        (bounds.y + bounds.height - range.content_padding_end - self.keyboard_top).max(0.0)
    }

    fn scroll_request(&self) -> Option<ScrollRequest> {
        let semantics = &self.container.semantics;
        let bounds = self.container.place.bounds;
        let dx = semantics.horizontal_scroll.map_or(0.0, |range| {
            caret_delta(
                (self.caret.x, self.caret.width),
                (bounds.x, bounds.width),
                range,
            )
        });
        let dy = semantics.vertical_scroll.map_or(0.0, |range| {
            // A container with no line above the keyboard shows the caret at
            // its own place. The next one brings it above the keyboard.
            let clear = Some(bounds.height - self.covered(range))
                .filter(|&clear| clear >= self.caret.height && !self.container.rests_on_items)
                .unwrap_or(bounds.height);
            caret_delta((self.caret.y, self.caret.height), (bounds.y, clear), range)
        });
        (dx.abs() + dy.abs() > AT_REST).then_some(ScrollRequest {
            action: semantics.scroll_by.clone()?,
            dx,
            dy,
        })
    }

    // The room that clears this container of the keyboard; none for one that
    // does not scroll down freely or that the keyboard leaves alone.
    fn keyboard_room(&self) -> Option<KeyboardRoom> {
        let extent = self.covered(self.container.semantics.vertical_scroll?);
        (extent > 0.0 && !self.container.rests_on_items).then_some(KeyboardRoom {
            container: self.container.node,
            content: self.container.content,
            extent,
        })
    }
}

// The scroll that shows a caret from `start` on in the viewport, with a
// margin; none for a caret that shows whole.
fn caret_delta(
    (start, size): (f32, f32),
    (viewport_start, viewport_size): (f32, f32),
    range: ScrollAxisRange,
) -> f32 {
    let range = range.with_bring_into_view_spec(BringIntoViewSpec::Default);
    if axis_delta(start, size, viewport_start, viewport_size, Some(range)) == 0.0 {
        return 0.0;
    }
    axis_delta(
        start - CARET_MARGIN,
        size + 2.0 * CARET_MARGIN,
        viewport_start,
        viewport_size,
        Some(range),
    )
}
