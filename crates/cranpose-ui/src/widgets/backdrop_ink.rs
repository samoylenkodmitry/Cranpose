//! Ink that takes light or dark from what lies behind it.

use std::{cell::RefCell, rc::Rc};

use cranpose_ui_graphics::{
    BlendMode, CompositingStrategy, GraphicsLayer, Size,
    backdrop_ink::{BackdropInkPass, backdrop_ink_effect},
};

use crate::{
    composable,
    modifier::Modifier,
    widgets::box_widget::{Box, BoxSpec},
};

/// Shows `content` of `size` at `alpha` in ink that takes light or dark from what lies
/// behind it: light ink over a dark backdrop, dark ink over a light one. Only
/// the coverage of the content counts, not its colors. A renderer without
/// shaders draws the content in its own colors.
///
/// Place it over a glass as its sibling. Inside the layer of the glass it
/// would find nothing behind it.
#[composable(no_skip)]
pub fn BackdropInk(size: Size, alpha: f32, content: impl FnMut() + 'static) {
    let content = Rc::new(RefCell::new(content));
    Box(
        Modifier::empty()
            .size(size)
            .graphics_layer(move || GraphicsLayer {
                alpha,
                compositing_strategy: CompositingStrategy::Offscreen,
                ..Default::default()
            }),
        BoxSpec::default(),
        move || {
            Box(
                Modifier::empty()
                    .fill_max_size()
                    .graphics_layer(move || GraphicsLayer {
                        backdrop_effect: Some(backdrop_ink_effect(BackdropInkPass::Ink, size)),
                        ..Default::default()
                    }),
                BoxSpec::default(),
                || {},
            );
            let content = Rc::clone(&content);
            Box(
                Modifier::empty()
                    .fill_max_size()
                    .graphics_layer(move || GraphicsLayer {
                        render_effect: Some(backdrop_ink_effect(BackdropInkPass::Cut, size)),
                        blend_mode: BlendMode::DstOut,
                        ..Default::default()
                    }),
                BoxSpec::default(),
                move || (content.borrow_mut())(),
            );
        },
    );
}
