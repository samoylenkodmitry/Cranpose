use std::{cell::Cell, rc::Rc};

use cranpose_ui_graphics::{Rect, WindowCoordinates};

use crate::modifier::Modifier;

impl Modifier {
    /// Publishes this node's local size and complete local-to-window mapping.
    /// Coordinates include placement, scrolling, and graphics-layer transforms.
    /// They use logical pixels in the window containing this node.
    pub fn report_window_coordinates(self, sink: Rc<Cell<WindowCoordinates>>) -> Self {
        self.then(Self::with_element(
            crate::modifier_nodes::WindowRectReporterElement::from_coordinates(sink),
        ))
    }

    /// Publishes this node's composited window rect (window coordinates,
    /// resolved through ancestor scroll placement and graphics-layer transforms)
    /// into `sink` every layout pass.
    ///
    /// It draws nothing and does not affect the layout.
    pub fn report_window_rect(self, sink: Rc<Cell<Rect>>) -> Self {
        self.then(Self::with_element(
            crate::modifier_nodes::WindowRectReporterElement::new(sink),
        ))
    }

    /// Publishes this node's composited window rect into observable state.
    /// State changes schedule composition, so anchored overlays follow layout,
    /// scrolling, graphics-layer transforms, and viewport changes.
    pub fn report_window_rect_state(self, sink: cranpose_core::MutableState<Rect>) -> Self {
        self.then(Self::with_element(
            crate::modifier_nodes::WindowRectReporterElement::from_state(sink),
        ))
    }

    /// Publishes this node's measured size (logical px) into `sink` on every
    /// measure pass — the `onSizeChanged` seam for consumers that need the
    /// resolved size outside layout (shader morph geometry, lens overlays).
    pub fn report_size(self, sink: Rc<Cell<cranpose_ui_graphics::Size>>) -> Self {
        self.then(Self::with_element(
            crate::modifier_nodes::SizeReporterElement::new(sink),
        ))
    }

    /// Publishes this node's measured size into observable state, so an
    /// actual size change schedules recomposition — size-reactive topology
    /// without a `BoxWithConstraints` subcompose boundary. Writes are
    /// equality-gated by `MutableState::set`, so a pass that re-measures the
    /// node at its current size schedules nothing and a threshold-style use
    /// (state feeds the CONTENT, the node's own size does not depend on it)
    /// settles in one extra pass. Content whose measured size depends on the
    /// reported size can still oscillate — the same self-referential hazard
    /// as Compose's `onSizeChanged`, and no gate can decide it for you.
    pub fn report_size_state(
        self,
        sink: cranpose_core::MutableState<cranpose_ui_graphics::Size>,
    ) -> Self {
        self.then(Self::with_element(
            crate::modifier_nodes::SizeReporterElement::from_state(sink),
        ))
    }
}
