use cranpose_ui_graphics::{Size, float::is_finite_positive};

use super::layout_options::TextLayoutOptions;

// The widths a text lays out between, the height a text that scales down
// fits in, and its options.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct TextFrame {
    pub(crate) min_width: f32,
    pub(crate) max_width: f32,
    pub(crate) max_height: f32,
    pub(crate) options: TextLayoutOptions,
}

impl TextFrame {
    // No width limit, lines ending only at line breaks.
    pub(super) fn unbounded(options: TextLayoutOptions) -> Self {
        Self {
            min_width: 0.0,
            max_width: f32::INFINITY,
            max_height: f32::INFINITY,
            options: options.normalized(),
        }
    }

    // The height a text under `options` fits in when `max_height` is the
    // most it may take: that height for a text that scales down, and no
    // limit for any other, whose layout does not depend on it.
    pub(crate) fn fitted_height(options: TextLayoutOptions, max_height: f32) -> f32 {
        let scales = options.overflow.scale_down_min_font_size_sp().is_some();
        if scales && is_finite_positive(max_height) {
            max_height
        } else {
            f32::INFINITY
        }
    }

    // From zero up to `max_width`; `None`, and a width that is not positive
    // and finite, is no limit.
    pub(crate) fn up_to(max_width: Option<f32>, options: TextLayoutOptions) -> Self {
        Self {
            max_width: max_width
                .filter(|width| is_finite_positive(*width))
                .unwrap_or(f32::INFINITY),
            ..Self::unbounded(options)
        }
    }

    // Exactly the width of a node's content of `size`, which the renderer
    // draws its text at, and its height for a text that scales down. A node
    // not laid out yet has no width, and no limit.
    pub(crate) fn drawn(size: Size, options: TextLayoutOptions) -> Self {
        let options = options.normalized();
        if is_finite_positive(size.width) {
            Self {
                min_width: size.width,
                max_width: size.width,
                max_height: Self::fitted_height(options, size.height),
                options,
            }
        } else {
            Self::up_to(None, options)
        }
    }
}
