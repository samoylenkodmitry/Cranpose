use cranpose_macros::composable;
use cranpose_ui::{
    Modifier, Size,
    text::{FontWeight, TextAlign},
    widgets::{Box, BoxSpec, Column, ColumnSpec, IconSpec, IconWith, Text},
};
use cranpose_ui_graphics::Color;
use cranpose_ui_layout::{Alignment, HorizontalAlignment};

use crate::theme::{liquid_colors, liquid_typography};

// The iOS 27 content-unavailable view, measured on the simulator at 3x: the
// title in the title 3 size at the body weight and the label color, the
// description centered below it in the same font and the secondary label
// color, then the actions 89/3 points under the description. A symbol stands
// above the title, which is bold then. It is 46.3 points wide and 36 tall in the
// secondary label color: a 24 by 24 icon drawn at 56 points.
const DESCRIPTION_GAP: f32 = 3.0;
const ACTIONS_GAP: f32 = 89.0 / 3.0;
const SYMBOL_SIZE: f32 = 56.0;
const SYMBOL_HEIGHT: f32 = 36.0;
const SYMBOL_GAP: f32 = 23.0;

/// A message in place of content that is not there: `symbol`, the path data of a
/// 24 by 24 icon, over `title`, then `description` centered under it, then
/// `actions`, such as a button that makes the content.
///
/// SwiftUI's `ContentUnavailableView`.
#[composable]
pub fn LiquidContentUnavailableView(
    modifier: Modifier,
    symbol: Option<&'static str>,
    title: &str,
    description: &str,
    actions: impl FnMut() + 'static,
) {
    let colors = liquid_colors();
    let typography = liquid_typography();
    let mut title_style = typography.title3;
    // The body weight, which bold text raises.
    title_style.span_style.font_weight = typography.body.span_style.font_weight;
    let mut description_style = title_style.clone();
    if symbol.is_some() {
        title_style.span_style.font_weight = Some(FontWeight::BOLD);
    }
    title_style.span_style.color = Some(colors.label);
    description_style.span_style.color = Some(colors.secondary_label);
    description_style.paragraph_style.text_align = TextAlign::Center;
    let (title, description) = (title.to_owned(), description.to_owned());
    let mut actions = actions;
    Column(
        modifier,
        ColumnSpec::default().horizontal_alignment(HorizontalAlignment::CenterHorizontally),
        move || {
            if let Some(symbol) = symbol {
                Symbol(symbol, colors.secondary_label);
            }
            Text(title.clone(), Modifier::empty(), title_style.clone());
            Text(
                description.clone(),
                Modifier::empty().padding_each(0.0, DESCRIPTION_GAP, 0.0, ACTIONS_GAP),
                description_style.clone(),
            );
            actions();
        },
    );
}

// The icon at its size over a box as tall as its ink.
#[composable]
fn Symbol(symbol: &'static str, color: Color) {
    Box(
        Modifier::empty()
            .padding_each(0.0, 0.0, 0.0, SYMBOL_GAP)
            .size(Size::new(SYMBOL_SIZE, SYMBOL_HEIGHT)),
        BoxSpec::default().content_alignment(Alignment::CENTER),
        move || {
            let whole = Modifier::empty().required_size(Size::new(SYMBOL_SIZE, SYMBOL_SIZE));
            let spec = IconSpec::sized(SYMBOL_SIZE).with_tint(color);
            IconWith(whole, symbol, spec, None);
        },
    );
}
