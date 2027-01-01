//! The alpha and color filter that a layer drawn in place lays over the
//! colors of its content.

use std::{
    hash::{Hash, Hasher},
    sync::Arc,
};

use cranpose_ui::Brush;
use cranpose_ui_graphics::{Color, ColorFilter, GraphicsLayer, RenderHash};

use crate::{layer_composition::folded_layer_alpha, style_shared::apply_paint_to_color};

/// The alpha and color filter of a layer drawn in place. Every color of the
/// layer's content takes them, as [`apply_layer_to_color`] applies them. A
/// text resolves the colors of its glyphs from its style and spans first.
/// Each resolved color then takes this paint.
///
/// [`apply_layer_to_color`]: crate::style_shared::apply_layer_to_color
#[derive(Clone, Debug, PartialEq)]
pub struct LayerPaint {
    alpha: f32,
    color_filter: Option<Arc<ColorFilter>>,
}

const _: () = assert!(
    size_of::<LayerPaint>() <= 16,
    "LayerPaint stays at most 16 B"
);

impl LayerPaint {
    /// The paint that leaves every color as it is.
    pub const NONE: Self = Self {
        alpha: 1.0,
        color_filter: None,
    };

    /// The alpha and color filter of `layer`.
    pub fn of(layer: &GraphicsLayer) -> Self {
        Self {
            alpha: layer.alpha,
            color_filter: layer
                .color_filter
                .as_ref()
                .map(|filter| Arc::new(filter.clone())),
        }
    }

    /// The paint of the content of `layer`, which lies within a layer of this
    /// paint: `layer`'s own first, then this one.
    pub fn within(&self, layer: &GraphicsLayer) -> Self {
        let color_filter = match &layer.color_filter {
            None => self.color_filter.clone(),
            Some(own) => Some(Arc::new(match &self.color_filter {
                None => own.clone(),
                Some(around) => own.compose(around),
            })),
        };
        Self {
            alpha: (self.alpha * folded_layer_alpha(layer)).clamp(0.0, 1.0),
            color_filter,
        }
    }

    /// The paint with no alpha of its own.
    pub fn without_alpha(&self) -> Self {
        Self {
            alpha: 1.0,
            color_filter: self.color_filter.clone(),
        }
    }

    /// The alpha that each color takes.
    pub fn alpha(&self) -> f32 {
        self.alpha
    }

    /// The color filter that each color takes after the alpha.
    pub fn color_filter(&self) -> Option<&ColorFilter> {
        self.color_filter.as_deref()
    }

    /// A layer that lays this paint over its content and does nothing else.
    pub fn layer(&self) -> GraphicsLayer {
        GraphicsLayer {
            alpha: self.alpha,
            color_filter: self.color_filter.as_deref().cloned(),
            ..GraphicsLayer::default()
        }
    }

    /// Whether the paint changes a color.
    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    pub fn paints(&self) -> bool {
        self.alpha != 1.0 || self.color_filter.is_some()
    }

    /// `color` under the paint: snapped to eight bits, then multiplied by the
    /// alpha and filtered. A paint that changes nothing leaves `color` as it
    /// is.
    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    pub fn color(&self, color: Color) -> Color {
        if self.paints() {
            apply_paint_to_color(color, self.alpha, self.color_filter.as_deref())
        } else {
            color
        }
    }

    /// `brush` with each of its colors under the paint.
    pub fn brush(&self, brush: Brush) -> Brush {
        if self.paints() {
            brush.map_colors(|color| self.color(color))
        } else {
            brush
        }
    }
}

impl Hash for LayerPaint {
    fn hash<H: Hasher>(&self, state: &mut H) {
        state.write_u32(self.alpha.to_bits());
        state.write_u64(
            self.color_filter
                .as_deref()
                .map_or(0, RenderHash::render_hash),
        );
    }
}
