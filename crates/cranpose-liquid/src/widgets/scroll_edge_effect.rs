use cranpose_macros::composable;
use cranpose_ui::{
    Dp, Modifier, density,
    widgets::{Box, BoxSpec},
};
use cranpose_ui_graphics::{
    Brush, Color, GradientBlurDirection, GradientBlurLevels, GradientBlurProfile, GraphicsLayer,
    LayerShape, Rect, TileMode, gradient_blur_dim_effect,
};

use crate::theme::{LiquidColors, liquid_colors};

// The iOS 27 scroll edge effects, measured on the simulator at 3x over
// black and white columns and stripes 3 and 12 points wide, scrolled under
// the status bar. The soft effect blurs by a radius that holds over the
// outer quarter of the effect and then eases off to nothing at its inner
// edge; in dark mode it also darkens toward the edge. The hard effect
// frosts evenly and ends at a hairline. Under a bar the same frost lets some
// of the sharp content through its inner part, up to a sixth at its edge.
const SOFT_RADIUS_LIGHT: f32 = 13.15;
const SOFT_RADIUS_DARK: f32 = 12.0;
// Native's soft kernel keeps fine detail where it blurs least: below half
// its radius the content shows through the half level.
const SOFT_PROFILE: GradientBlurProfile = GradientBlurProfile {
    ramp_start: 0.25,
    ramp_end: 1.0,
    levels: GradientBlurLevels::SharpAndHalf,
};
// How much of black the dark soft effect lays over the content, from its
// outer edge to its inner edge.
const SOFT_DIM_DARK: [(f32, f32); 6] = [
    (0.0, 0.46),
    (0.29, 0.43),
    (0.48, 0.35),
    (0.68, 0.19),
    (0.87, 0.03),
    (1.0, 0.0),
];
// How much of the page color the fade lays over the content, from its outer
// edge to its inner edge, measured on a chat of an iOS 27 application whose
// words scroll under the title.
const FADE_TINT: [(f32, f32); 6] = [
    (0.0, 0.92),
    (0.35, 0.86),
    (0.55, 0.72),
    (0.75, 0.42),
    (0.9, 0.12),
    (1.0, 0.0),
];
const FROST_LIGHT: Frost = Frost {
    radius: 13.05,
    tint: Color::rgba(1.0, 1.0, 1.0, 0.54),
    hairline: Color::rgba(0.0, 0.0, 0.0, 0.10),
};
const FROST_DARK: Frost = Frost {
    radius: 11.8,
    tint: Color::rgba(14.0 / 255.0, 14.0 / 255.0, 14.0 / 255.0, 0.60),
    hairline: Color::rgba(1.0, 1.0, 1.0, 0.10),
};
const BAR_PROFILE: GradientBlurProfile = GradientBlurProfile {
    ramp_start: 0.6,
    ramp_end: 1.0,
    levels: GradientBlurLevels::SharpAndWide,
};
const BAR_INNER_SHARE: f32 = 0.84;

struct Frost {
    radius: f32,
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
    /// The content blurs more toward the edge and fades into
    /// [`LiquidColors::background`], with no line where the effect ends. The
    /// words of a title over it stay readable without a bar behind them.
    #[default]
    Fade,
    /// The content blurs more toward the edge, and in dark mode darkens
    /// too, with no line where the effect ends: `.soft`, the look of a bare
    /// edge under the status bar.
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
    Box(
        style.cover(modifier, edge, &colors, 1.0),
        BoxSpec::default(),
        || {},
    );
}

impl LiquidScrollEdgeEffectStyle {
    // The effect at `strength`, which grows from 0 to 1 while the content
    // scrolls under a bar.
    pub(super) fn cover(
        self,
        modifier: Modifier,
        edge: LiquidScrollEdge,
        colors: &LiquidColors,
        strength: f32,
    ) -> Modifier {
        match self {
            Self::Fade => fade(modifier, edge, colors.background, strength),
            Self::Soft => soft(modifier, edge, colors.is_dark, strength),
            Self::Hard => hard(modifier, edge, colors, strength),
            Self::Bar => bar_frost(modifier, edge, colors, strength),
        }
    }
}

// The direction from the outer edge to the inner one.
fn inward(edge: LiquidScrollEdge) -> GradientBlurDirection {
    match edge {
        LiquidScrollEdge::Top => GradientBlurDirection::TopToBottom,
        LiquidScrollEdge::Bottom => GradientBlurDirection::BottomToTop,
    }
}

fn soft_blur(modifier: Modifier, edge: LiquidScrollEdge, strength: f32) -> Modifier {
    modifier.backdrop_gradient_blur(
        Dp(SOFT_RADIUS_LIGHT * strength),
        Dp(0.0),
        inward(edge),
        SOFT_PROFILE,
    )
}

fn fade(modifier: Modifier, edge: LiquidScrollEdge, page: Color, strength: f32) -> Modifier {
    soft_blur(modifier, edge, strength).draw_behind(move |scope| {
        let height = scope.size().height;
        let (outer, inner) = match edge {
            LiquidScrollEdge::Top => (0.0, height),
            LiquidScrollEdge::Bottom => (height, 0.0),
        };
        let stops = FADE_TINT
            .map(|(place, tint)| (place, page.with_alpha(page.a() * tint * strength)))
            .to_vec();
        scope.draw_rect(Brush::vertical_gradient_stops(
            stops,
            outer,
            inner,
            TileMode::Clamp,
        ));
    })
}

fn soft(modifier: Modifier, edge: LiquidScrollEdge, dark: bool, strength: f32) -> Modifier {
    if !dark {
        return soft_blur(modifier, edge, strength);
    }
    let direction = inward(edge);
    let radius_px = SOFT_RADIUS_DARK * strength * density().density();
    modifier.graphics_layer(move || GraphicsLayer {
        backdrop_effect: Some(gradient_blur_dim_effect(
            radius_px,
            0.0,
            direction,
            SOFT_PROFILE,
            SOFT_DIM_DARK.map(|(place, dim)| (place, dim * strength)),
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

fn hard(
    modifier: Modifier,
    edge: LiquidScrollEdge,
    colors: &LiquidColors,
    strength: f32,
) -> Modifier {
    let frost = frost(colors);
    let blurred = modifier.backdrop_blur(Dp(frost.radius * strength));
    frost.tint_to_hairline(blurred, edge, strength)
}

fn bar_frost(
    modifier: Modifier,
    edge: LiquidScrollEdge,
    colors: &LiquidColors,
    strength: f32,
) -> Modifier {
    let frost = frost(colors);
    let radius = frost.radius * strength;
    let blurred = modifier.backdrop_gradient_blur(
        Dp(radius),
        Dp(radius * BAR_INNER_SHARE),
        inward(edge),
        BAR_PROFILE,
    );
    frost.tint_to_hairline(blurred, edge, strength)
}

impl Frost {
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
