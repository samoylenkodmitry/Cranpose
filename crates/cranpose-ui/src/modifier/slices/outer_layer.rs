use std::{borrow::Cow, rc::Rc};

use cranpose_ui_graphics::{GraphicsLayer, Rect, RoundedCornerShape, Size};

use super::super::coordinator_rect::CoordinatorRect;

#[derive(Clone)]
pub(super) struct OuterLayer {
    pub(super) draw_boundary: usize,
    pub(super) clip_to_bounds: bool,
    pub(super) coordinator: Option<CoordinatorRect>,
    pub(super) graphics_layer: Option<Box<GraphicsLayer>>,
    pub(super) graphics_layer_resolver: Option<Rc<dyn Fn() -> GraphicsLayer>>,
    pub(super) corner_shape: Option<RoundedCornerShape>,
}

/// One clip or graphics layer chained before a node's innermost layer.
#[derive(Clone, Copy)]
pub struct OuterLayerSlice<'a>(&'a OuterLayer);

impl<'a> OuterLayerSlice<'a> {
    pub(super) fn new(layer: &'a OuterLayer) -> Self {
        Self(layer)
    }

    /// Index into [`ModifierNodeSlices::draw_commands`](super::ModifierNodeSlices::draw_commands)
    /// where the draw commands belonging inside this layer begin.
    #[inline]
    pub fn draw_boundary(&self) -> usize {
        self.0.draw_boundary
    }

    /// Returns whether this outer layer clips its content to its bounds.
    #[inline]
    pub fn clip_to_bounds(&self) -> bool {
        self.0.clip_to_bounds
    }

    /// The rounded corner shape this outer layer's clip cuts with, or `None`
    /// when it does not clip to its bounds or sets no corner shape.
    #[inline]
    pub fn clip_shape(&self) -> Option<RoundedCornerShape> {
        self.0
            .clip_to_bounds
            .then_some(self.0.corner_shape)
            .flatten()
    }

    /// The bounds of this outer layer in a node of `node_size`.
    #[inline]
    pub fn layer_bounds(&self, node_size: Size) -> Rect {
        self.0
            .coordinator
            .as_ref()
            .map_or_else(|| Rect::from_size(node_size), |coord| coord.rect(node_size))
    }

    /// Returns the graphics layer properties of this outer layer, or `None`
    /// when it carries none.
    #[inline]
    pub fn graphics_layer(&self) -> Option<Cow<'a, GraphicsLayer>> {
        if let Some(resolve) = self.0.graphics_layer_resolver.as_ref() {
            Some(Cow::Owned(resolve()))
        } else {
            self.0.graphics_layer.as_deref().map(Cow::Borrowed)
        }
    }
}
