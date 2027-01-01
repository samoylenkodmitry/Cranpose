//! The caret of a field as one of the scroll containers round it sees it.

use cranpose_foundation::{BringIntoViewSpec, ScrollAxisRange};
use cranpose_ui_graphics::{Point, Rect};

use super::KeyboardRoom;
use crate::{
    layout::{ScrollContainer, ScrollPath},
    scroll_reveal::{ScrollRequest, axis_delta},
};

// The room between the caret and the edge that hid it.
const CARET_MARGIN: f32 = 12.0;
// A distance that is worth no scroll.
const AT_REST: f32 = 0.5;

// The caret and the top of the keyboard in the layout coordinates of a
// container.
pub(super) struct CaretSight {
    container: ScrollContainer,
    caret: Rect,
    keyboard_top: f32,
}

impl CaretSight {
    pub(super) fn new(
        path: ScrollPath,
        nth: usize,
        caret: Rect,
        keyboard_top: f32,
    ) -> Option<Self> {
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

    pub(super) fn is_hidden(&self) -> bool {
        self.caret.y + self.caret.height > self.keyboard_top + AT_REST
    }

    // How much of the container the keyboard covers, without the padding at
    // the end of its content.
    fn covered(&self, range: ScrollAxisRange) -> f32 {
        let bounds = self.container.place.bounds;
        (bounds.y + bounds.height - range.content_padding_end - self.keyboard_top).max(0.0)
    }

    pub(super) fn scroll_request(&self) -> Option<ScrollRequest> {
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
    pub(super) fn keyboard_room(&self) -> Option<KeyboardRoom> {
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
