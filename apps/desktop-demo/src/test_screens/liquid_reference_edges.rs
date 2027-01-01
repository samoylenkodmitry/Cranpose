// The twins of the native scroll edges: stripes under a bar at the top or the
// bottom of the screen.

use cranpose::{
    composable,
    liquid::prelude::*,
    local_safe_area_insets,
    widgets::{Box, BoxSpec, Row, RowSpec, Text},
    Alignment, Brush, Color, Modifier, Rect,
};

use super::body;

// The native fixture's stripes and solids under the top edge, 100 points
// wide each: black, stripes that alternate black and white every 3 points,
// stripes that alternate every 12, and white to the right edge. Variant 0
// starts them below the status bar, as the native list at rest; the others
// run them under it, as the native list scrolled. Variant 2 frosts the edge
// with the hard style, 3, 4, 6 and 7 with the bars' own frost to the bottom of
// the bar that stands over it in the native variant, and the others soften
// it. Variants 11 to 13 frost the bottom edge too, from the top of a bar.
#[composable]
pub(super) fn ReferenceScrollEdge(variant: usize) {
    let insets = local_safe_area_insets().current();
    let (bar, style) = scroll_edge_bar(variant);
    Box(
        Modifier::empty().fill_max_size(),
        BoxSpec::default(),
        move || {
            Row(
                Modifier::empty().fill_max_size().padding_each(
                    0.0,
                    if variant == 0 { insets.top } else { 0.0 },
                    0.0,
                    0.0,
                ),
                RowSpec::default(),
                || ReferenceStripes(Modifier::empty().fill_max_height()),
            );
            LiquidScrollEdgeEffect(
                Modifier::empty().fill_max_width().height(insets.top + bar),
                LiquidScrollEdge::Top,
                style,
            );
            if variant == 6 || variant == 7 {
                Box(
                    Modifier::empty()
                        .offset(0.0, insets.top)
                        .fill_max_width()
                        .height(bar),
                    BoxSpec::default().content_alignment(Alignment::CENTER),
                    || {
                        Text("Bar", Modifier::empty(), body());
                    },
                );
            }
            if (11..=13).contains(&variant) {
                ReferenceBottomBar();
            }
            if matches!(variant, 5 | 8 | 9) {
                Box(
                    Modifier::empty().fill_max_size(),
                    BoxSpec::default().content_alignment(Alignment::BOTTOM_START),
                    || {
                        LiquidToolbar(Modifier::empty(), |toolbar| {
                            toolbar.button("Edit", || {});
                            toolbar.flexible_space();
                            toolbar.button("Share", || {});
                        });
                    },
                );
            }
        },
    );
}

// A bar 44 points tall over the home indicator, with its frost.
#[composable]
fn ReferenceBottomBar() {
    let bottom = local_safe_area_insets().current().bottom;
    Box(
        Modifier::empty().fill_max_size(),
        BoxSpec::default().content_alignment(Alignment::BOTTOM_START),
        move || {
            LiquidScrollEdgeEffect(
                Modifier::empty().fill_max_width().height(bottom + 44.0),
                LiquidScrollEdge::Bottom,
                LiquidScrollEdgeEffectStyle::Bar,
            );
            Box(
                Modifier::empty()
                    .padding_each(0.0, 0.0, 0.0, bottom)
                    .fill_max_width()
                    .height(44.0),
                BoxSpec::default().content_alignment(Alignment::CENTER),
                || {
                    Text("Bar", Modifier::empty(), body());
                },
            );
        },
    );
}

// The height of the bar over the top edge in scroll edge variant `variant`
// and the style of the effect under it.
fn scroll_edge_bar(variant: usize) -> (f32, LiquidScrollEdgeEffectStyle) {
    match variant {
        2 => (0.0, LiquidScrollEdgeEffectStyle::Hard),
        3 | 4 => (54.0, LiquidScrollEdgeEffectStyle::Bar),
        6 => (44.0, LiquidScrollEdgeEffectStyle::Bar),
        7 => (100.0, LiquidScrollEdgeEffectStyle::Bar),
        _ => (0.0, LiquidScrollEdgeEffectStyle::Soft),
    }
}

// The four columns of the scroll edge fixture for a row, each as tall as
// `height` says.
#[composable]
pub(super) fn ReferenceStripes(height: Modifier) {
    for column in 0..4 {
        let width = if column == 3 {
            Modifier::empty().weight(1.0)
        } else {
            Modifier::empty().width(100.0)
        };
        Box(
            width
                .then(height.clone())
                .draw_behind(move |scope| stripes(scope, column)),
            BoxSpec::default(),
            || {},
        );
    }
}

// Column `column` of the scroll edge fixture: black, stripes with a period of
// 6 points, stripes with a period of 24, or white.
fn stripes(scope: &mut dyn cranpose::DrawScope, column: usize) {
    let size = scope.size();
    let period: f32 = match column {
        0 => {
            scope.draw_rect(Brush::solid(Color::BLACK));
            return;
        }
        1 => 6.0,
        2 => 24.0,
        _ => {
            scope.draw_rect(Brush::solid(Color::WHITE));
            return;
        }
    };
    scope.draw_rect(Brush::solid(Color::WHITE));
    let mut x = 0.0;
    while x < size.width {
        scope.draw_rect_at(
            Rect {
                x,
                y: 0.0,
                width: (period * 0.5).min(size.width - x),
                height: size.height,
            },
            Brush::solid(Color::BLACK),
        );
        x += period;
    }
}
