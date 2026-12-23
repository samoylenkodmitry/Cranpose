use cranpose_macros::composable;
use cranpose_ui::{
    Dp, Modifier, density,
    widgets::{Box, BoxSpec},
};
use cranpose_ui_graphics::{
    Brush, Color, GradientBlurDirection, GradientBlurLevels, GradientBlurProfile, GradientBlurTail,
    GraphicsLayer, LayerShape, Rect, gradient_blur_dim_effect,
};

use crate::theme::{LiquidColors, liquid_colors};

// The iOS 27 scroll edge effects, measured on the simulator at 3x over
// black and white columns and stripes 3 and 12 points wide, scrolled under
// the status bar. Each blurs twice: by a sigma of about 3 points and, for more
// than half of the mix, by one of about 28. The soft effect holds its radius
// over its outer part and then eases off to nothing at its inner edge; in dark
// mode it also darkens toward the edge. The hard effect frosts evenly and ends
// at a hairline. Under a bar the same frost lets some of the sharp content
// through its inner part, up to an eighth at its edge.
const TAIL_RADIUS: f32 = 56.0;
const SOFT_LIGHT: Blur = Blur {
    radius: 6.0,
    tail_share: 0.57,
    tail_lighten: 0.53,
};
const SOFT_DARK: Blur = Blur {
    radius: 6.0,
    tail_share: 0.51,
    tail_lighten: 0.0,
};
// How much of black the dark soft effect lays over the content, from its
// outer edge to its inner edge.
const SOFT_DIM_DARK: [(f32, f32); 6] = [
    (0.0, 0.467),
    (0.28, 0.442),
    (0.48, 0.371),
    (0.67, 0.191),
    (0.8, 0.067),
    (0.95, 0.0),
];
const FROST_LIGHT: Frost = Frost {
    blur: Blur {
        radius: 5.7,
        tail_share: 0.54,
        tail_lighten: 0.65,
    },
    tint: Color::rgba(1.0, 1.0, 1.0, 0.54),
    hairline: Color::rgba(0.0, 0.0, 0.0, 0.10),
};
const FROST_DARK: Frost = Frost {
    blur: Blur {
        radius: 7.1,
        tail_share: 0.55,
        tail_lighten: 0.0,
    },
    tint: Color::rgba(12.0 / 255.0, 12.0 / 255.0, 12.0 / 255.0, 0.605),
    hairline: Color::rgba(1.0, 1.0, 1.0, 0.10),
};
const BAR_INNER_SHARE: f32 = 0.87;

struct Blur {
    radius: f32,
    tail_share: f32,
    tail_lighten: f32,
}

impl Blur {
    fn tail(&self) -> Option<GradientBlurTail> {
        Some(GradientBlurTail {
            radius_scale: TAIL_RADIUS / self.radius,
            share: self.tail_share,
            lighten: self.tail_lighten,
        })
    }

    // Native's soft kernel keeps fine detail where it blurs least: below half
    // its radius the content shows through the half level.
    fn soft_profile(&self, ramp_start: f32, ramp_end: f32) -> GradientBlurProfile {
        GradientBlurProfile {
            ramp_start,
            ramp_end,
            levels: GradientBlurLevels::SharpAndHalf { tail: self.tail() },
        }
    }

    fn frost_profile(&self) -> GradientBlurProfile {
        GradientBlurProfile {
            ramp_start: 0.6,
            ramp_end: 1.0,
            levels: GradientBlurLevels::SharpAndWide { tail: self.tail() },
        }
    }
}

struct Frost {
    blur: Blur,
    tint: Color,
    hairline: Color,
}

/// The edge of a scrolling container that a [`LiquidScrollEdgeEffect`]
/// covers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LiquidScrollEdge {
    /// The top edge, under the status bar or a bar above the content.
    #[default]
    Top,
    /// The bottom edge, under the home indicator or a bar below the content.
    Bottom,
}

/// How a [`LiquidScrollEdgeEffect`] sets the content apart from what
/// stands over the edge. UIKit's `UIScrollEdgeEffect.Style`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LiquidScrollEdgeEffectStyle {
    /// The content blurs more toward the edge, and in dark mode darkens
    /// too, with no line where the effect ends: `.soft`, the look of a bare
    /// edge under the status bar.
    #[default]
    Soft,
    /// The content frosts evenly under the whole effect, which ends at a
    /// hairline: `.hard`.
    Hard,
    /// The hard frost under a bar, whose inner part lets some of the sharp
    /// content through: the look of UIKit's `.automatic` and `.hard` alike
    /// under a navigation bar and under any bar with a
    /// `UIScrollEdgeElementContainerInteraction`, and of SwiftUI's
    /// `safeAreaBar`.
    Bar,
}

/// Blurs the scrolling content that passes under it, as iOS does under the
/// status bar and the bars of a scroll view. Place it after the scrolling
/// content in a `Box`, sized by `modifier` to the edge's safe area inset
/// plus the height of any bar over that edge, so its blur reads the content
/// sliding underneath. `edge` names the edge of the effect that lies on the
/// container's edge.
///
/// iOS draws nothing over a list that rests at that edge. Compose the effect
/// while content lies under it, `scroll.value() > 0.0` for the top edge: its
/// blur reaches 60 dp and would shade the bare edge.
///
/// UIKit's `UIScrollView.topEdgeEffect` and `bottomEdgeEffect`, SwiftUI's
/// `scrollEdgeEffectStyle(_:for:)`.
#[composable]
pub fn LiquidScrollEdgeEffect(
    modifier: Modifier,
    edge: LiquidScrollEdge,
    style: LiquidScrollEdgeEffectStyle,
) {
    let colors = liquid_colors();
    // The effect is decoration: readers reach the content under it.
    let modifier = modifier.hide_from_accessibility();
    let modifier = match style {
        LiquidScrollEdgeEffectStyle::Soft => soft(modifier, edge, colors.is_dark),
        LiquidScrollEdgeEffectStyle::Hard => hard(modifier, edge, &colors),
        LiquidScrollEdgeEffectStyle::Bar => bar_frost(modifier, edge, &colors, 1.0),
    };
    Box(modifier, BoxSpec::default(), || {});
}

// The direction from the outer edge to the inner one.
fn inward(edge: LiquidScrollEdge) -> GradientBlurDirection {
    match edge {
        LiquidScrollEdge::Top => GradientBlurDirection::TopToBottom,
        LiquidScrollEdge::Bottom => GradientBlurDirection::BottomToTop,
    }
}

fn soft(modifier: Modifier, edge: LiquidScrollEdge, dark: bool) -> Modifier {
    let direction = inward(edge);
    if !dark {
        return modifier.backdrop_gradient_blur(
            Dp(SOFT_LIGHT.radius),
            Dp(0.0),
            direction,
            SOFT_LIGHT.soft_profile(0.22, 1.1),
        );
    }
    let radius_px = SOFT_DARK.radius * density().density();
    modifier.graphics_layer(move || GraphicsLayer {
        backdrop_effect: Some(gradient_blur_dim_effect(
            radius_px,
            0.0,
            direction,
            SOFT_DARK.soft_profile(0.16, 1.125),
            SOFT_DIM_DARK,
        )),
        shape: LayerShape::Rectangle,
        clip: true,
        ..Default::default()
    })
}

fn frost(colors: &LiquidColors) -> Frost {
    if colors.is_dark {
        FROST_DARK
    } else {
        FROST_LIGHT
    }
}

fn hard(modifier: Modifier, edge: LiquidScrollEdge, colors: &LiquidColors) -> Modifier {
    let frost = frost(colors);
    frost.over(modifier, edge, 1.0, 1.0)
}

// The frost of a bar at `strength`, which grows from 0 to 1 while the content
// scrolls under the bar.
pub(super) fn bar_frost(
    modifier: Modifier,
    edge: LiquidScrollEdge,
    colors: &LiquidColors,
    strength: f32,
) -> Modifier {
    frost(colors).over(modifier, edge, strength, BAR_INNER_SHARE)
}

impl Frost {
    // The frost at `strength`, whose radius falls to `inner_share` of itself at
    // the inner edge.
    fn over(
        &self,
        modifier: Modifier,
        edge: LiquidScrollEdge,
        strength: f32,
        inner_share: f32,
    ) -> Modifier {
        let radius = self.blur.radius * strength;
        let blurred = modifier.backdrop_gradient_blur(
            Dp(radius),
            Dp(radius * inner_share),
            inward(edge),
            self.blur.frost_profile(),
        );
        self.tint_to_hairline(blurred, edge, strength)
    }

    fn tint_to_hairline(
        &self,
        modifier: Modifier,
        edge: LiquidScrollEdge,
        strength: f32,
    ) -> Modifier {
        let faded = |color: Color| Brush::solid(color.with_alpha(color.a() * strength));
        let tint = faded(self.tint);
        let hairline = faded(self.hairline);
        // One physical pixel.
        let thickness = 1.0 / density().density();
        modifier.draw_behind(move |scope| {
            let size = scope.size();
            scope.draw_rect(tint.clone());
            let y = match edge {
                LiquidScrollEdge::Top => size.height - thickness,
                LiquidScrollEdge::Bottom => 0.0,
            };
            scope.draw_rect_at(
                Rect {
                    x: 0.0,
                    y,
                    width: size.width,
                    height: thickness,
                },
                hairline.clone(),
            );
        })
    }
}
