use std::{cell::RefCell, rc::Rc};

use cranpose_macros::composable;
use cranpose_ui::{
    EdgeInsets, Modifier, ScrollState, SettlePolicy,
    text::{SpanStyle, TextStyle},
    widgets::{Box, BoxSpec, Row, RowSpec, Text},
};
use cranpose_ui_graphics::GraphicsLayer;
use cranpose_ui_layout::{Alignment, VerticalAlignment};

use super::scroll_edge_effect::{LiquidScrollEdge, LiquidScrollEdgeEffectStyle};
use crate::theme::{liquid_colors, liquid_typography};

/// Configuration for [`LiquidNavBar`].
#[derive(Clone, Debug, PartialEq)]
pub struct LiquidNavBarSpec {
    /// The title, shown large while the content is at the top and inline once the content scrolled.
    pub title: String,
    /// Scroll distance (dp) over which the large title collapses.
    pub collapse_range: f32,
    /// What the system draws over the window's edges at the bar's place: the
    /// status bar above it and a notch at its sides. The bar keeps its title
    /// and its buttons inside and frosts the content up to the window's top.
    /// Zero for a bar that stands below the status bar.
    pub window_insets: EdgeInsets,
    /// How the content that scrolled under the bar shows there.
    pub edge_style: LiquidScrollEdgeEffectStyle,
}

impl LiquidNavBarSpec {
    /// Creates a spec for a bar titled `title`, whose large title collapses over 52 dp of
    /// scrolling.
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            collapse_range: 52.0,
            window_insets: EdgeInsets::default(),
            edge_style: LiquidScrollEdgeEffectStyle::default(),
        }
    }

    /// Returns the spec of a bar at the window's top edge, under the system bars that `insets`
    /// measure. Compose's `windowInsets` of a `TopAppBar`: pass
    /// `local_safe_area_insets().current()`.
    pub fn with_window_insets(mut self, insets: EdgeInsets) -> Self {
        self.window_insets = insets;
        self
    }

    /// Returns the spec of a bar over content that shows as `style` says.
    /// [`LiquidScrollEdgeEffectStyle::Bar`] is the frost of `UINavigationBar`
    /// with a hairline under it.
    pub fn with_edge_style(mut self, style: LiquidScrollEdgeEffectStyle) -> Self {
        self.edge_style = style;
        self
    }
}

const BAR_HEIGHT: f32 = 52.0;
const LARGE_TITLE_HEIGHT: f32 = 52.0;
// How far below the bar the fade ends, so the content at the bar's bottom
// edge is already part faded.
const FADE_BELOW_BAR: f32 = 16.0;

/// A large-title navigation bar driven by the content's [`ScrollState`]
/// (offset 0 = top). `leading`/`trailing` compose the bar buttons.
///
/// The bar installs a settle policy on the scroll so it can never rest inside
/// the large-title collapse band — releasing (or wheel-idling) mid-band snaps
/// to fully expanded or fully collapsed, exactly like `UINavigationBar`. The
/// large title composes UNDER the band, so mid-collapse it slides beneath
/// the blur instead of floating readable next to the inline title.
///
/// The band is the [`LiquidScrollEdgeEffect`](super::LiquidScrollEdgeEffect)
/// of [`LiquidNavBarSpec::edge_style`]. It covers the content from the
/// window's top edge to the bar's bottom edge and grows with the collapse. A
/// [`LiquidScrollEdgeEffectStyle::Fade`] ends a little below the bar.
///
/// Place the bar *after* the scrolling content inside a `Box` so its blur
/// reads the content sliding underneath.
#[composable]
pub fn LiquidNavBar(
    modifier: Modifier,
    spec: LiquidNavBarSpec,
    scroll: ScrollState,
    leading: impl FnMut() + 'static,
    trailing: impl FnMut() + 'static,
) {
    let colors = liquid_colors();
    let typography = liquid_typography();
    let leading = Rc::new(RefCell::new(leading));
    let trailing = Rc::new(RefCell::new(trailing));

    let collapse_range = spec.collapse_range;
    if !cranpose_core::DIAGNOSTICS.disable_nav_snap.is_set() {
        scroll.set_settle_policy(Some(large_title_settle_policy(collapse_range)));
    }
    let scroll_offset = scroll.value();

    let progress = (scroll_offset / spec.collapse_range.max(1.0)).clamp(0.0, 1.0);
    let title = spec.title;
    let insets = spec.window_insets;
    let edge_style = spec.edge_style;

    Box(modifier, BoxSpec::default(), move || {
        LargeTitle(
            title.clone(),
            progress,
            -scroll_offset.min(collapse_range),
            insets,
        );

        if progress > 0.0 {
            let below = match edge_style {
                LiquidScrollEdgeEffectStyle::Fade => FADE_BELOW_BAR,
                _ => 0.0,
            };
            let band = Modifier::empty()
                .fill_max_width()
                .required_height(insets.top + BAR_HEIGHT + below);
            Box(
                edge_style.cover(band, LiquidScrollEdge::Top, &colors, progress),
                BoxSpec::default(),
                || {},
            );
        }

        let inline_alpha = ((progress - 0.5) * 2.0).clamp(0.0, 1.0);
        let inline_title = title.clone();
        let inline_typography = typography.clone();
        let leading = Rc::clone(&leading);
        let trailing = Rc::clone(&trailing);
        Row(
            Modifier::empty()
                .padding_each(insets.left, insets.top, insets.right, 0.0)
                .fill_max_width()
                .height(BAR_HEIGHT)
                .padding_horizontal(10.0),
            RowSpec::default().vertical_alignment(VerticalAlignment::CenterVertically),
            move || {
                (leading.borrow_mut())();
                let style = TextStyle {
                    span_style: SpanStyle {
                        color: Some(colors.label.with_alpha(inline_alpha)),
                        ..inline_typography.headline.span_style.clone()
                    },
                    ..inline_typography.headline.clone()
                };
                let inline_title = inline_title.clone();
                Box(
                    Modifier::empty().weight(1.0),
                    BoxSpec::default().content_alignment(Alignment::CENTER),
                    move || {
                        let modifier = if progress >= 0.5 {
                            Modifier::empty()
                        } else {
                            Modifier::empty().hide_from_accessibility()
                        };
                        Text(inline_title.clone(), modifier, style.clone());
                    },
                );
                (trailing.borrow_mut())();
            },
        );
    });
}

// The title under the bar, which slides up by `slide` and fades out over the
// first part of the collapse.
#[composable]
fn LargeTitle(title: String, progress: f32, slide: f32, insets: EdgeInsets) {
    let alpha = (1.0 - progress * 1.6).clamp(0.0, 1.0);
    if alpha <= 0.0 {
        return;
    }
    let typography = liquid_typography().large_title;
    let style = TextStyle {
        span_style: SpanStyle {
            color: Some(liquid_colors().label.with_alpha(alpha)),
            ..typography.span_style.clone()
        },
        ..typography
    };
    Box(
        Modifier::empty()
            .offset(insets.left + 16.0, insets.top + BAR_HEIGHT)
            .height(LARGE_TITLE_HEIGHT)
            .graphics_layer(move || GraphicsLayer {
                translation_y: slide,
                ..Default::default()
            }),
        BoxSpec::default().content_alignment(Alignment::new(
            cranpose_ui_layout::HorizontalAlignment::Start,
            VerticalAlignment::CenterVertically,
        )),
        move || {
            let modifier = if progress < 0.5 {
                Modifier::empty()
            } else {
                Modifier::empty().hide_from_accessibility()
            };
            Text(title.clone(), modifier, style.clone());
        },
    );
}

pub(super) fn large_title_settle_policy(collapse_range: f32) -> SettlePolicy {
    let range = collapse_range.max(1.0);
    SettlePolicy::new(move |proposed: f32, _velocity: f32| {
        if proposed <= 0.0 || proposed >= range {
            proposed
        } else if proposed < range * 0.5 {
            0.0
        } else {
            range
        }
    })
}

/// Total height the bar family occupies while expanded (inline bar + large
/// title) below the top of its window insets: with them, the content's top
/// padding.
pub fn liquid_nav_bar_expanded_height() -> f32 {
    BAR_HEIGHT + LARGE_TITLE_HEIGHT
}

#[cfg(test)]
#[path = "tests/nav_bar_tests.rs"]
mod tests;
