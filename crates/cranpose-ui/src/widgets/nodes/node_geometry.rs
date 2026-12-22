//! Placed layout state and pre-resolved slice rects read in one slab borrow.

use cranpose_ui_graphics::{CornerRadii, Rect};

use super::{LayoutNode, LayoutState};
use crate::{draw::DrawCommand, modifier::ModifierNodeSlices};

/// Placed layout state and coordinator-resolved slice geometry for a node,
/// read under a single thread-local layout-slab borrow.
#[derive(Clone, Copy, Debug)]
pub struct NodeGeometry {
    layout_state: LayoutState,
    layer_bounds: Rect,
    text_rect: Rect,
    first_background: Option<(Rect, Option<CornerRadii>)>,
}

impl NodeGeometry {
    /// Reads `node`'s placed layout state and slice rects for `slices` in one
    /// thread-local borrow, or returns `None` when the node is not placed.
    #[cfg_attr(not(any(target_arch = "wasm32", target_os = "espidf")), inline)]
    pub fn of_placed(node: &LayoutNode, slices: &ModifierNodeSlices) -> Option<Self> {
        let handle = node.parts_handle();
        node.with_parts(|parts, key| {
            let layout_state = parts.layout_state().snapshot(key);
            if !layout_state.is_placed() {
                return None;
            }
            let size = layout_state.size();
            let known = (handle, parts);
            let layer_bounds = slices.layer_bounds_in(size, known);
            let text_rect = if slices.has_text() {
                slices.text_content_rect_in(size, known)
            } else {
                Rect::from_size(size)
            };
            let first_background = match slices.draw_commands().first() {
                Some(DrawCommand::Background(background)) => {
                    Some(background.shape_in_parts(size, known))
                }
                _ => None,
            };
            Some(Self {
                layout_state,
                layer_bounds,
                text_rect,
                first_background,
            })
        })
    }

    /// Returns the node's layout state snapshot.
    #[inline]
    pub fn layout_state(&self) -> LayoutState {
        self.layout_state
    }

    /// Returns the layer bounds resolved for this node's slices.
    #[inline]
    pub fn layer_bounds(&self) -> Rect {
        self.layer_bounds
    }

    /// Returns the text content rect resolved for this node's slices.
    #[inline]
    pub fn text_content_rect(&self) -> Rect {
        self.text_rect
    }

    /// Returns the resolved shape of the first background draw command, if any.
    #[inline]
    pub fn first_background_shape(&self) -> Option<(Rect, Option<CornerRadii>)> {
        self.first_background
    }
}
