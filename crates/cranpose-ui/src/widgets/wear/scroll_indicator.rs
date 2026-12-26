//! The curved indicator a round watch puts at 3 o'clock.
//!
//! The geometry is [`crate::round_scroll_indicator`], which is golden-tested
//! against where the shipping Compose build puts pixels on 454x454 and 384x384
//! displays. This module is the widget around it: it reads a list's layout,
//! turns it into three segments, and draws them.
//!
//! Two things about this indicator are not guessable and are worth restating
//! where the drawing is. It is **three segments with a gap at each end of the
//! thumb**, not a thumb painted over a continuous rail — drawing a full-length
//! track underneath gives a visibly different picture. And a segment shorter
//! than its own stroke is drawn as a **circle that shrinks and fades on the
//! same fraction**, so a segment leaving the screen dwindles to a dot instead
//! of stopping at one round cap's width.

use cranpose_core::NodeId;
use cranpose_ui_graphics::{DrawScope, Stroke, StrokeCap};

use crate::{
    composable,
    modifier::{Brush, Color, Modifier, Point},
    round_scroll_indicator::{
        IndicatorGeometry, IndicatorPart, IndicatorSegment, ScalingList, indicator_arc,
        indicator_segments, scaling_list_geometry,
    },
    widgets::{
        Canvas,
        wear::{scaling_list::WearScalingListState, theme::WearColors},
    },
};

/// How a [`ScrollIndicator`] is drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScrollIndicatorSpec {
    /// Colors of the indicator.
    pub colors: WearColors,
    /// How visible the whole indicator is.
    ///
    /// Wear fades this to zero two seconds after the last scroll, so a
    /// screenshot of a settled screen shows no indicator at all. That is a
    /// policy, not geometry, and an app with an always-on indicator sets this
    /// to `1.0` and never animates it — which is why the widget takes an alpha
    /// rather than owning a timer.
    pub alpha: f32,
}

impl Default for ScrollIndicatorSpec {
    fn default() -> Self {
        Self {
            colors: WearColors::default(),
            alpha: 1.0,
        }
    }
}

impl ScrollIndicatorSpec {
    /// Sets the colors of the indicator.
    pub fn colors(mut self, colors: WearColors) -> Self {
        self.colors = colors;
        self
    }

    /// Sets how visible the whole indicator is, from 0.0 (hidden) to 1.0 (fully visible).
    pub fn alpha(mut self, alpha: f32) -> Self {
        self.alpha = alpha;
        self
    }
}

/// The thumb for a scaling list.
///
/// The thumb is measured in **fractional item indices**, which is what
/// `ScalingLazyColumnStateAdapter` does and what
/// [`scaling_list_geometry`] ports: its length is the share of the *items* on
/// screen and its position is how many items are left, so a list whose rows
/// differ in height puts it somewhere a pixel model cannot. The two answers
/// agree only on a list of uniform rows that is as tall as its content, and a
/// Wear list has a header. Measured against the shipping Compose build on a
/// settled Settings screen, by integrating the indicator's ink across the
/// stroke band row by row: the thumb's centroid was 5.97 device pixels below
/// Compose's at 192dp and 7.73 at 227dp under the flat model, and is 0.61 and
/// 0.83 under this one.
///
/// Whether a list is scrollable at all is a separate question, and Wear leaves
/// it to `ScreenScaffold` rather than to the adapter — checking
/// `canScrollBackward || canScrollForward`, regardless of whether the raw rows
/// fit inside the viewport. Here that is asked against the list's own travel
/// (`info.travel() > 0`), so a short centring list whose rows still travel
/// across the centre line shows an indicator, while an unscrollable list shows
/// none.
///
/// Read during draw, it subscribes that draw to the layout of the list. A list
/// that becomes scrollable gets its indicator too.
pub fn indicator_for_scaling_list(state: &WearScalingListState) -> Option<IndicatorGeometry> {
    let info = state.layout_info();
    let travel = info.travel();
    if !travel.is_finite() || travel <= 0.0 || !info.viewport.is_finite() || info.viewport <= 0.0 {
        return None;
    }
    state.with_indicator_list(|thumb, list| {
        let mut geometry = scaling_list_geometry(thumb, list)?;
        if !adapter_has_travel(list) {
            let scrolled = info.scrolled();
            let position = if scrolled.is_finite() {
                (scrolled / travel).clamp(0.0, 1.0)
            } else {
                0.0
            };
            geometry.offset = position * (1.0 - geometry.thumb);
        }
        Some(geometry)
    })
}

// Whether Wear's item-index adapter has non-zero travel across this list's
// scroll range. When every row fits on screen and the auto-centring padding
// does not extend both virtual ends past the viewport edges at the scroll
// extremes, `position_fraction` collapses to a constant even though the list
// scrolls between item centres; `indicator_for_scaling_list` then tracks
// `scrolled / travel` while keeping the adapter's thumb length.
fn adapter_has_travel(list: ScalingList<'_>) -> bool {
    let (Some(first), Some(last)) = (list.visible.first(), list.visible.last()) else {
        return false;
    };
    if first.index > 0 || last.index + 1 < list.total {
        return true;
    }
    let half = list.viewport * 0.5;
    let start_at_bottom =
        first.start_offset - list.before_padding - (last.start_offset + last.size * 0.5);
    let end_at_top = last.start_offset + last.size + list.after_padding
        - (first.start_offset + first.size * 0.5);
    start_at_bottom < -half && end_at_top > half
}

/// Draws the indicator into a scope whose bounds are the whole display.
///
/// Split out from the composable so it can be tested against a bare
/// `DrawScopeDefault` and reused by an app that still draws its own screens.
pub fn draw_scroll_indicator(
    scope: &mut dyn DrawScope,
    geometry: IndicatorGeometry,
    spec: ScrollIndicatorSpec,
) {
    let size = scope.size();
    let radius = size.width.min(size.height) * 0.5;
    if radius <= 0.0 || !radius.is_finite() || spec.alpha <= 0.0 {
        return;
    }
    let centre = Point {
        x: size.width * 0.5,
        y: size.height * 0.5,
    };
    let arc = indicator_arc(radius);
    if arc.centreline() <= 0.0 {
        return;
    }
    let stroke = Stroke::new(arc.width()).with_cap(StrokeCap::Round);
    for (part, segment) in indicator_segments(arc, geometry, spec.alpha) {
        let color = match part {
            IndicatorPart::Track => spec.colors.indicator_track,
            IndicatorPart::Thumb => spec.colors.indicator_thumb,
        };
        match segment {
            IndicatorSegment::Arc {
                start,
                sweep,
                alpha,
            } => {
                if sweep <= 0.0 || alpha <= 0.0 {
                    continue;
                }
                scope.draw_arc(
                    Brush::Solid(with_alpha(color, alpha)),
                    centre,
                    arc.centreline(),
                    start,
                    sweep,
                    stroke,
                );
            }
            IndicatorSegment::Dot {
                angle,
                radius: dot,
                alpha,
            } => {
                if dot <= 0.0 || alpha <= 0.0 {
                    continue;
                }
                scope.draw_circle(
                    Brush::Solid(with_alpha(color, alpha)),
                    Point {
                        x: centre.x + arc.centreline() * angle.cos(),
                        y: centre.y + arc.centreline() * angle.sin(),
                    },
                    dot,
                );
            }
        }
    }
}

fn with_alpha(color: Color, alpha: f32) -> Color {
    Color::rgba(color.0, color.1, color.2, color.3 * alpha)
}

/// The curved scroll indicator, sized to the display it sits on.
///
/// It draws nothing when the list cannot scroll, which is what Wear does.
#[composable]
pub fn ScrollIndicator(
    modifier: Modifier,
    state: WearScalingListState,
    spec: ScrollIndicatorSpec,
) -> NodeId {
    let draw_state = state;
    Canvas(
        modifier.fill_max_size(),
        move |scope: &mut dyn DrawScope| {
            if let Some(geometry) = indicator_for_scaling_list(&draw_state) {
                draw_scroll_indicator(scope, geometry, spec);
            }
        },
    )
}

#[cfg(test)]
#[path = "tests/scroll_indicator_tests.rs"]
mod tests;
