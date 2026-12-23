use std::rc::Rc;

use cranpose_animation::{AnimationType, Easing, animateFloatAsState, spring, tween};
use cranpose_macros::composable;
use cranpose_ui::{
    GraphicsLayer, Indication, Modifier, Point, SemanticsConfiguration, SemanticsExpand,
    SemanticsWidgetRole, Size, rememberMutableInteractionSource,
    widgets::{
        AnimatedVisibility, Box, BoxSpec, Column, ColumnSpec, Row, RowSpec, Text,
        expand_vertically_with, shrink_vertically_with,
    },
};
use cranpose_ui_graphics::{Color, CompositingStrategy, DrawScope};
use cranpose_ui_layout::VerticalAlignment;

use super::chevron::{Chevron, ChevronTip};
use crate::theme::{liquid_colors, liquid_typography};

// The iOS 27 disclosure chevron, measured on the simulator at 3x: a right
// chevron 7 points wide and 12 tall, 2/3 points from the row's trailing
// edge, which turns a quarter turn down as the group opens. It turns about
// the center of a frame 32/3 points wide at that edge, so the open chevron
// sits 7/6 points lower and further leading than the closed one. Its stroke
// width is fitted to the measured ink.
const CHEVRON: Chevron = Chevron {
    width: 7.0,
    height: 12.0,
    stroke: 1.87,
    tip: ChevronTip::Right,
};
const CHEVRON_TRAILING_INSET: f32 = 2.0 / 3.0;
const CHEVRON_FRAME_WIDTH: f32 = 32.0 / 3.0;
// The label row is at least 27 points tall, and the content's first line
// starts 1 point below it.
const ROW_MIN_HEIGHT: f32 = 27.0;
const CONTENT_GAP: f32 = 1.0;
// The share of its opacity that the label row keeps under a finger.
const PRESSED_ALPHA: f32 = 0.2;

// SwiftUI's spring of half a second without a bounce, whose stiffness is the
// square of a full turn in that time. The chevron, the height of the group and
// the opacity of a released row follow it.
fn motion() -> AnimationType {
    spring(1.0, 157.91)
}

/// A label in the accent color with a chevron at the trailing edge that
/// shows or hides `content` below it. `expanded` is owned by the caller; a
/// tap on the label row asks `on_expanded_change` for the other state. The
/// row dims under the finger. The chevron turns and the group grows over its
/// content on the iOS spring; closing hides the content at once. Readers hear
/// the label as a button that is expanded or collapsed.
///
/// SwiftUI's `DisclosureGroup(label, isExpanded:)`.
#[composable]
pub fn LiquidDisclosureGroup(
    modifier: Modifier,
    label: &str,
    expanded: bool,
    on_expanded_change: impl Fn(bool) + 'static,
    content: impl Fn() + 'static,
) {
    let colors = liquid_colors();
    let typography = liquid_typography();
    let mut label_style = typography.body;
    label_style.span_style.color = Some(colors.accent);
    let turn = animateFloatAsState(f32::from(expanded), motion(), "liquid-disclosure-chevron");
    let interaction = rememberMutableInteractionSource();
    let (row_alpha, dimming) = if interaction.collectIsPressedAsState().get() {
        (PRESSED_ALPHA, tween(0, Easing::LinearEasing))
    } else {
        (1.0, motion())
    };
    let row_alpha = animateFloatAsState(row_alpha, dimming, "liquid-disclosure-press");
    let chevron_color = colors.label;
    let on_expanded_change: Rc<dyn Fn(bool)> = Rc::new(on_expanded_change);
    let label = label.to_owned();
    let content: Rc<dyn Fn()> = Rc::new(content);
    Column(modifier, ColumnSpec::default(), move || {
        let toggle = Rc::clone(&on_expanded_change);
        let reader = Rc::clone(&on_expanded_change);
        let label_text = label.clone();
        let label_style = label_style.clone();
        Row(
            Modifier::empty()
                .fill_max_width()
                .height_in(ROW_MIN_HEIGHT, f32::INFINITY)
                .graphics_layer(move || dimmed(row_alpha.value()))
                .press_interaction_source(interaction)
                .clickable_with_indication(Indication::NONE, move |_| toggle(!expanded))
                .semantics(move |config: &mut SemanticsConfiguration| {
                    config.role = Some(SemanticsWidgetRole::Button);
                    let reader = Rc::clone(&reader);
                    let action = SemanticsExpand::new(move || {
                        reader(!expanded);
                        true
                    });
                    if expanded {
                        config.collapse = Some(action);
                    } else {
                        config.expand = Some(action);
                    }
                }),
            RowSpec::default().vertical_alignment(VerticalAlignment::CenterVertically),
            move || {
                Text(
                    label_text.clone(),
                    Modifier::empty().weight(1.0),
                    label_style.clone(),
                );
                Box(
                    Modifier::empty()
                        .size(Size::new(CHEVRON_FRAME_WIDTH, CHEVRON.height))
                        .graphics_layer(move || GraphicsLayer {
                            rotation_z: 90.0 * turn.value(),
                            ..Default::default()
                        })
                        .draw_behind(move |scope| draw_chevron(scope, chevron_color)),
                    BoxSpec::default(),
                    || {},
                );
            },
        );
        AnimatedVisibility(
            expanded,
            expand_vertically_with(VerticalAlignment::Top, |_| 0.0).with_animation(motion()),
            shrink_vertically_with(VerticalAlignment::Top, |_| 0.0).with_animation(motion()),
            {
                let content = Rc::clone(&content);
                move || {
                    let content = Rc::clone(&content);
                    let modifier = Modifier::empty().fill_max_width();
                    let modifier = if expanded {
                        modifier
                    } else {
                        modifier.graphics_layer(|| dimmed(0.0))
                    };
                    Box(
                        modifier.padding_each(0.0, CONTENT_GAP, 0.0, 0.0),
                        BoxSpec::default(),
                        move || content(),
                    );
                }
            },
        );
    });
}

// A layer whose parts do not overlap, so each of them takes the opacity itself.
fn dimmed(alpha: f32) -> GraphicsLayer {
    GraphicsLayer {
        alpha,
        compositing_strategy: CompositingStrategy::ModulateAlpha,
        ..Default::default()
    }
}

// A right chevron at the trailing edge of the scope, centered vertically.
fn draw_chevron(scope: &mut dyn DrawScope, color: Color) {
    let size = scope.size();
    let center = Point::new(
        size.width - CHEVRON_TRAILING_INSET - CHEVRON.width * 0.5,
        size.height * 0.5,
    );
    CHEVRON.draw(scope, center, color);
}
