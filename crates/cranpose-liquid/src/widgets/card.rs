use std::{cell::RefCell, rc::Rc};

use cranpose_animation::animateColorAsState;
use cranpose_core::{CompositionLocalProvider, remember};
use cranpose_macros::composable;
use cranpose_ui::{
    Indication, LayoutModifierMeasureResult, Modifier, Size, rememberMutableInteractionSource,
    text::{SpanStyle, TextStyle},
    widgets::{Box, BoxSpec, Column, ColumnSpec, Text, local_popup_viewport},
};
use cranpose_ui_graphics::{Brush, CornerRadii, Rect};

use crate::{
    material::{LiquidModifierExt, LiquidShape},
    motion::LiquidMotion,
    theme::{liquid_colors, liquid_typography, local_in_list_section},
};

const CARD_RADIUS: f32 = 20.0;
// The iOS 27 inset grouped section, measured on the simulator at 3x.
const SECTION_RADIUS: f32 = 26.0;

// The iOS 27 list row, measured on the simulator at 3x in plain and inset
// grouped tables 300 to 402 points wide. A row with one line of text takes
// 52 points, the separator at its bottom included.
const ROW_HEIGHT: f32 = 52.0;
const ROW_PADDING: f32 = 12.0;
const SEPARATOR_THICKNESS: f32 = 1.0;
// The narrowest row with wide margins: a table 320 points wide still takes
// the narrow ones and one 340 points wide the wide ones.
const WIDE_ROW: f32 = 330.0;

// The space between each side of a row and its content, and between the leading
// side and the separator.
fn content_margin(width: f32) -> f32 {
    if width >= WIDE_ROW { 20.0 } else { 16.0 }
}

// The space between the separator and the trailing side. The separator of a
// plain list keeps 8 points from that side and 16 from the window's, here
// for a list in the middle of a window `window_width` wide.
fn separator_end_margin(width: f32, in_section: bool, window_width: f32) -> f32 {
    if in_section && width >= WIDE_ROW {
        return 20.0;
    }
    (16.0 - (window_width - width).max(0.0) * 0.5).max(8.0)
}

/// Theme-aware surface container using the current Liquid color roles.
#[composable]
pub fn Surface(modifier: Modifier, content: impl FnMut() + 'static) {
    let color = liquid_colors().surface;
    Box(
        modifier.draw_behind(move |scope| {
            scope.draw_round_rect(Brush::solid(color), CornerRadii::uniform(12.0));
        }),
        BoxSpec::default(),
        content,
    );
}

/// Theme-aware elevated card container.
#[composable]
pub fn Card(modifier: Modifier, content: impl FnMut() + 'static) {
    LiquidCard(modifier, content);
}

/// An elevated glass pane with the grouped-inset card look: a resting pane
/// that transmits its backdrop through the translucent surface wash.
#[composable]
pub fn LiquidCard(modifier: Modifier, content: impl FnMut() + 'static) {
    let colors = liquid_colors();
    let base = Modifier::empty().glass_effect(
        super::glass_surface::card_surface_material(colors.label)
            .shape(LiquidShape::RoundedRect(CARD_RADIUS)),
    );
    Box(modifier.then(base), BoxSpec::default(), content);
}

/// A titled group of rows on one flat card, iOS's inset grouped list section.
/// The card has the surface color and cuts its rows at its rounded corners.
/// Place it on a background of another color: [`LiquidCard`] is the glass one.
#[composable]
pub fn LiquidListSection(
    modifier: Modifier,
    header: impl Into<String>,
    content: impl FnMut() + 'static,
) {
    let colors = liquid_colors();
    let typography = liquid_typography();
    let header = header.into();
    let content = Rc::new(RefCell::new(content));
    Column(modifier, ColumnSpec::default(), move || {
        if !header.is_empty() {
            let style = TextStyle {
                span_style: SpanStyle {
                    color: Some(colors.secondary_label),
                    ..typography.footnote.span_style.clone()
                },
                ..typography.footnote.clone()
            };
            Text(
                header.to_uppercase(),
                Modifier::empty().padding_each(20.0, 0.0, 20.0, 6.0),
                style,
            );
        }
        let content = Rc::clone(&content);
        let card = Modifier::empty()
            .fill_max_width()
            .rounded_corners(SECTION_RADIUS)
            .background(colors.surface)
            .clip_to_bounds();
        CompositionLocalProvider([local_in_list_section().provides(true)], move || {
            let content = Rc::clone(&content);
            Column(card, ColumnSpec::default(), move || {
                (content.borrow_mut())();
            });
        });
    });
}

/// Configuration for [`LiquidListRow`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LiquidListRowSpec {
    /// Draw a hairline separator under the row.
    pub separator: bool,
}

impl LiquidListRowSpec {
    /// Returns the spec with the hairline separator under the row turned on or off.
    pub fn with_separator(mut self, separator: bool) -> Self {
        self.separator = separator;
        self
    }
}

/// One tappable row of a list or a [`LiquidListSection`]: a press wash and an
/// optional hairline separator. The row is at least 52 points tall, centres
/// `content` between its top and bottom and keeps it 20 points from its sides,
/// or 16 when it is narrower than 330 points.
#[composable]
pub fn LiquidListRow(
    modifier: Modifier,
    spec: LiquidListRowSpec,
    on_click: impl Fn() + 'static,
    content: impl FnMut() + 'static,
) {
    let colors = liquid_colors();
    let interaction = rememberMutableInteractionSource();
    let pressed = interaction.collectIsPressedAsState();
    let wash = animateColorAsState(
        if pressed.get() {
            colors.surface_pressed
        } else {
            colors.surface_pressed.with_alpha(0.0)
        },
        LiquidMotion::snappy(),
        "row-wash",
    );

    let separator = spec.separator;
    let separator_color = colors.separator;
    let in_section = local_in_list_section().current();
    let window = local_popup_viewport().current();
    let base = Modifier::empty()
        .fill_max_width()
        .press_interaction_source(interaction)
        .clickable_with_indication(Indication::NONE, move |_point| {
            on_click();
        })
        .draw_behind(move |scope| {
            let size = scope.size();
            scope.draw_rect(Brush::solid(wash.get()));
            if separator {
                let start = content_margin(size.width);
                let end = separator_end_margin(size.width, in_section, window.get().width);
                scope.draw_rect_at(
                    Rect {
                        x: start,
                        y: size.height - SEPARATOR_THICKNESS,
                        width: (size.width - start - end).max(0.0),
                        height: SEPARATOR_THICKNESS,
                    },
                    Brush::solid(separator_color),
                );
            }
        })
        .then(remember(row_layout).with(Clone::clone));

    Box(modifier.then(base), BoxSpec::default(), content);
}

// Lays the content of a row out between its margins, centred in its height.
fn row_layout() -> Modifier {
    Modifier::empty().layout(|_, content, constraints| {
        let margin = content_margin(constraints.max_width);
        let placeable = content.measure(constraints.deflate(margin * 2.0, ROW_PADDING * 2.0));
        let (width, height) = constraints.constrain(
            placeable.width() + margin * 2.0,
            (placeable.height() + ROW_PADDING * 2.0).max(ROW_HEIGHT),
        );
        LayoutModifierMeasureResult::new(
            Size::new(width, height),
            margin,
            (height - placeable.height()) * 0.5,
        )
    })
}

#[cfg(test)]
#[path = "tests/card_tests.rs"]
mod tests;
