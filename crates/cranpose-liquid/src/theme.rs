//! Liquid theme: semantic colors, the iOS-style type ramp, and glass defaults,
//! provided to the subtree through composition locals — the analogue of
//! `MaterialTheme`.

use std::cell::OnceCell;

use cranpose_core::{CompositionLocal, CompositionLocalProvider, compositionLocalOf};
use cranpose_macros::composable;
use cranpose_ui::text::{FontWeight, SpanStyle, TextStyle, TextUnit};
use cranpose_ui_graphics::Color;

use crate::{
    appearance::GlassTintAmount,
    palette::{self, LIGHT_ACCENT, LiquidPalette},
};

/// Whether the theme follows the OS appearance or is pinned.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum SchemeMode {
    /// Follow [`cranpose_services::isSystemInDarkTheme`] live.
    #[default]
    Auto,
    /// Always use the light palette.
    Light,
    /// Always use the dark palette.
    Dark,
}

/// Semantic color palette mirroring the iOS system palette.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LiquidColors {
    /// True when this is the dark palette (drives glass exposure/tints).
    pub is_dark: bool,
    /// Primary text.
    pub label: Color,
    /// Secondary text (subtitles, captions).
    pub secondary_label: Color,
    /// Tertiary text (placeholders, disabled).
    pub tertiary_label: Color,
    /// Hairline separators.
    pub separator: Color,
    /// Filled control track (chips, search fields).
    pub fill: Color,
    /// Lighter fill for nested controls.
    pub secondary_fill: Color,
    /// The iOS system fill: the track of a progress bar.
    pub system_fill: Color,
    /// The iOS tertiary fill: the track of a gauge.
    pub tertiary_fill: Color,
    /// The iOS quaternary fill: the band across a wheel picker.
    pub quaternary_fill: Color,
    /// Resting tint of a glass surface pane (cards, planks): the surface
    /// role at pane translucency, so the backdrop transmits through it.
    pub surface_glass: Color,
    /// Window background (grouped style).
    pub background: Color,
    /// The iOS system background: white in light mode, black in dark, the
    /// fill of a rounded-border text field.
    pub system_background: Color,
    /// Elevated surface (cards, list sections).
    pub surface: Color,
    /// Pressed surface wash.
    pub surface_pressed: Color,
    /// Accent (interactive) color.
    pub accent: Color,
    /// Content on accent fills.
    pub on_accent: Color,
    /// Destructive action color.
    pub destructive: Color,
    /// Success color.
    pub success: Color,
    /// Active switch track.
    pub toggle_on: Color,
    /// Inactive switch track.
    pub toggle_off: Color,
    /// Warning color.
    pub warning: Color,
    /// Tint mixed over glass materials.
    pub glass_tint: Color,
    /// Hairline stroke drawn around glass shapes.
    pub glass_stroke: Color,
}

impl LiquidColors {
    /// The light palette, with `accent` as the accent color.
    pub fn light(accent: Color) -> Self {
        Self {
            is_dark: false,
            label: Color::BLACK,
            secondary_label: Color::from_rgba_u8(60, 60, 67, 153),
            tertiary_label: Color::from_rgba_u8(60, 60, 67, 76),
            separator: Color::from_rgba_u8(60, 60, 60, 30),
            fill: Color::from_rgba_u8(120, 120, 128, 40),
            secondary_fill: Color::from_rgba_u8(120, 120, 128, 28),
            system_fill: Color::from_rgba_u8(120, 120, 128, 51),
            tertiary_fill: Color::from_rgba_u8(118, 118, 128, 31),
            quaternary_fill: Color::from_rgba_u8(116, 116, 128, 20),
            surface_glass: Color::from_rgba_u8(255, 255, 255, 191),
            background: Color::from_rgb_u8(242, 242, 247),
            system_background: Color::WHITE,
            surface: Color::WHITE,
            surface_pressed: Color::from_rgb_u8(226, 226, 231),
            accent,
            on_accent: Color::WHITE,
            destructive: Color::from_rgb_u8(255, 56, 60),
            success: Color::from_rgb_u8(52, 199, 89),
            toggle_on: accent,
            toggle_off: Color::from_rgba_u8(60, 60, 67, 76),
            warning: Color::from_rgb_u8(255, 141, 40),
            glass_tint: Color::from_rgba_u8(255, 255, 255, 18),
            glass_stroke: Color::from_rgba_u8(255, 255, 255, 120),
        }
    }

    /// The dark palette, with `accent` as the accent color.
    pub fn dark(accent: Color) -> Self {
        Self {
            is_dark: true,
            label: Color::WHITE,
            secondary_label: Color::from_rgba_u8(235, 235, 245, 153),
            tertiary_label: Color::from_rgba_u8(235, 235, 245, 76),
            separator: Color::from_rgba_u8(84, 84, 88, 128),
            fill: Color::from_rgba_u8(120, 120, 128, 70),
            secondary_fill: Color::from_rgba_u8(120, 120, 128, 50),
            system_fill: Color::from_rgba_u8(120, 120, 128, 92),
            tertiary_fill: Color::from_rgba_u8(118, 118, 128, 61),
            quaternary_fill: Color::from_rgba_u8(118, 118, 128, 46),
            surface_glass: Color::from_rgba_u8(28, 28, 30, 184),
            background: Color::from_rgb_u8(10, 10, 12),
            system_background: Color::BLACK,
            surface: Color::from_rgb_u8(28, 28, 30),
            surface_pressed: Color::from_rgb_u8(44, 44, 46),
            accent,
            on_accent: Color::WHITE,
            destructive: Color::from_rgb_u8(255, 66, 69),
            success: Color::from_rgb_u8(48, 209, 88),
            toggle_on: accent,
            toggle_off: Color::from_rgba_u8(235, 235, 245, 76),
            warning: Color::from_rgb_u8(255, 146, 48),
            glass_tint: Color::from_rgba_u8(20, 20, 24, 40),
            glass_stroke: Color::from_rgba_u8(255, 255, 255, 46),
        }
    }

    /// The palette for a person who asked the system for more contrast: the
    /// secondary and tertiary labels, the separator, the fills and the glass
    /// edge move toward the label color, and the off toggle darkens. The
    /// system's blue, red, green and orange take their darker shade in light
    /// and their lighter one in dark; a color of the app's own stays.
    pub fn with_more_contrast(mut self) -> Self {
        palette::strengthen(&mut self);
        self.secondary_label = self
            .secondary_label
            .with_alpha(self.secondary_label.a().max(0.9));
        self.tertiary_label = self
            .tertiary_label
            .with_alpha(self.tertiary_label.a().max(0.7));
        self.separator = self.separator.with_alpha(self.separator.a().max(0.6));
        self.fill = self.fill.with_alpha(self.fill.a().max(0.32));
        self.secondary_fill = self
            .secondary_fill
            .with_alpha(self.secondary_fill.a().max(0.24));
        self.system_fill = self.system_fill.with_alpha(self.system_fill.a().max(0.4));
        self.tertiary_fill = self
            .tertiary_fill
            .with_alpha(self.tertiary_fill.a().max(0.32));
        self.glass_stroke = self.glass_stroke.with_alpha(self.glass_stroke.a().max(0.9));
        self.toggle_off = if self.is_dark {
            Color::from_rgb_u8(142, 142, 147)
        } else {
            Color::from_rgb_u8(99, 99, 108)
        };
        self
    }
}

/// The iOS text-style ramp. The defaults run from 34 sp for `large_title` down to 11 sp for
/// `caption2`.
#[derive(Clone, Debug, PartialEq)]
pub struct LiquidTypography {
    /// The largest title. Default: 34 sp, bold.
    pub large_title: TextStyle,
    /// The first-level title. Default: 28 sp, bold.
    pub title1: TextStyle,
    /// The second-level title. Default: 22 sp, bold.
    pub title2: TextStyle,
    /// The third-level title. Default: 20 sp, semi bold.
    pub title3: TextStyle,
    /// The heading of a section or a row. Default: 17 sp, semi bold.
    pub headline: TextStyle,
    /// The text of the main content. Default: 17 sp, regular.
    pub body: TextStyle,
    /// Text a little smaller than the main content. Default: 16 sp, regular.
    pub callout: TextStyle,
    /// A line under a headline. Default: 15 sp, regular.
    pub subheadline: TextStyle,
    /// Notes under content. Default: 13 sp, regular.
    pub footnote: TextStyle,
    /// A caption. Default: 12 sp, regular.
    pub caption1: TextStyle,
    /// The smallest caption. Default: 11 sp, regular.
    pub caption2: TextStyle,
}

fn ramp_style(size_sp: f32, weight: FontWeight) -> TextStyle {
    TextStyle {
        span_style: SpanStyle {
            font_size: TextUnit::Sp(size_sp),
            font_weight: Some(weight),
            ..Default::default()
        },
        ..Default::default()
    }
}

impl LiquidTypography {
    /// The ramp for a person who asked the system for bold text: every style
    /// gains two hundred of weight, so body text reads semi bold and titles
    /// extra bold.
    pub fn bolder(self) -> Self {
        Self {
            large_title: bolder(self.large_title),
            title1: bolder(self.title1),
            title2: bolder(self.title2),
            title3: bolder(self.title3),
            headline: bolder(self.headline),
            body: bolder(self.body),
            callout: bolder(self.callout),
            subheadline: bolder(self.subheadline),
            footnote: bolder(self.footnote),
            caption1: bolder(self.caption1),
            caption2: bolder(self.caption2),
        }
    }
}

fn bolder(mut style: TextStyle) -> TextStyle {
    let weight = style.span_style.font_weight.unwrap_or(FontWeight::NORMAL);
    style.span_style.font_weight = Some(FontWeight((weight.0 + 200).min(900)));
    style
}

impl Default for LiquidTypography {
    fn default() -> Self {
        Self {
            large_title: ramp_style(34.0, FontWeight::BOLD),
            title1: ramp_style(28.0, FontWeight::BOLD),
            title2: ramp_style(22.0, FontWeight::BOLD),
            title3: ramp_style(20.0, FontWeight::SEMI_BOLD),
            headline: ramp_style(17.0, FontWeight::SEMI_BOLD),
            body: ramp_style(17.0, FontWeight::NORMAL),
            callout: ramp_style(16.0, FontWeight::NORMAL),
            subheadline: ramp_style(15.0, FontWeight::NORMAL),
            footnote: ramp_style(13.0, FontWeight::NORMAL),
            caption1: ramp_style(12.0, FontWeight::NORMAL),
            caption2: ramp_style(11.0, FontWeight::NORMAL),
        }
    }
}

/// How a [`crate::LiquidSegmentedControl`] looks. [`Self::system`] is the
/// system control; an app gives its controls another look with
/// [`ProvideLiquidSegmentedStyle`].
///
/// ```rust,ignore
/// let colors = liquid_colors();
/// let style = LiquidSegmentedStyle {
///     indicator: colors.accent,
///     selected_label: colors.on_accent,
///     ..LiquidSegmentedStyle::system(&colors, &liquid_typography())
/// };
/// ProvideLiquidSegmentedStyle(style, || settings());
/// ```
#[derive(Clone, Debug, PartialEq)]
pub struct LiquidSegmentedStyle {
    /// The track under the segments.
    pub track: Color,
    /// The lens over the chosen segment at rest. A held lens clears to glass.
    pub indicator: Color,
    /// The labels of the segments.
    pub label: Color,
    /// The label of the chosen segment while the lens rests over it. While
    /// the lens is held, the label moves to [`Self::label`] as the indicator
    /// clears.
    pub selected_label: Color,
    /// The labels' text. The chosen segment's label is one weight heavier.
    pub text: TextStyle,
    /// The height of the control.
    pub height: f32,
}

impl LiquidSegmentedStyle {
    /// The system control: a white lens on a light track, or a gray lens on a
    /// dark one, with every label in the label color.
    pub fn system(colors: &LiquidColors, typography: &LiquidTypography) -> Self {
        let mut text = typography.subheadline.clone();
        text.span_style.font_size = TextUnit::Sp(13.0);
        text.span_style.font_weight = Some(FontWeight::NORMAL);
        let (track, indicator) = if colors.is_dark {
            (
                Color::from_rgb_u8(28, 28, 31),
                Color::from_rgb_u8(90, 90, 95),
            )
        } else {
            (Color::from_rgb_u8(238, 238, 239), Color::WHITE)
        };
        Self {
            track,
            indicator,
            label: colors.label,
            selected_label: colors.label,
            text,
            height: 32.0,
        }
    }
}

/// Theme configuration passed to [`LiquidTheme`].
#[derive(Clone, Debug, PartialEq, Default)]
pub struct LiquidThemeSpec {
    /// Generated system colors or a complete custom palette.
    pub palette: LiquidPalette,
    /// The text styles of the theme.
    pub typography: LiquidTypography,
    /// How much tint every glass surface has, 50 percent by default as in iOS 27.
    /// iOS gives apps no access to the amount set in its Settings.
    pub glass_tint_amount: GlassTintAmount,
}

impl LiquidThemeSpec {
    /// Uses generated colors with the blue accent of iOS 27 and default typography and glass
    /// strength.
    pub fn system(scheme: SchemeMode) -> Self {
        Self {
            palette: LiquidPalette::System {
                scheme,
                accent: None,
            },
            ..Self::default()
        }
    }

    /// Uses generated colors with an explicit accent and default typography and glass strength.
    pub fn system_with_accent(scheme: SchemeMode, accent: Color) -> Self {
        Self {
            palette: LiquidPalette::System {
                scheme,
                accent: Some(accent),
            },
            ..Self::default()
        }
    }
}

fn theme_local<T: Clone + PartialEq + 'static>(
    cell: impl FnOnce(&crate::thread_state::LiquidThreadState) -> &OnceCell<CompositionLocal<T>>,
    default: fn() -> T,
) -> CompositionLocal<T> {
    crate::thread_state::with(|locals| {
        cell(locals)
            .get_or_init(|| compositionLocalOf(default))
            .clone()
    })
}

fn local_liquid_colors() -> CompositionLocal<LiquidColors> {
    theme_local(
        |locals| &locals.colors,
        || LiquidColors::light(LIGHT_ACCENT),
    )
}

fn local_liquid_typography() -> CompositionLocal<LiquidTypography> {
    theme_local(|locals| &locals.typography, LiquidTypography::default)
}

fn local_liquid_glass_tint_amount() -> CompositionLocal<GlassTintAmount> {
    theme_local(|locals| &locals.glass_tint, GlassTintAmount::default)
}

// Whether a `LiquidListSection` surrounds this point of the composition.
pub(crate) fn local_in_list_section() -> CompositionLocal<bool> {
    theme_local(|locals| &locals.in_list_section, || false)
}

fn local_liquid_segmented_style() -> CompositionLocal<Option<LiquidSegmentedStyle>> {
    theme_local(|locals| &locals.segmented, || None)
}

// Whether a `LiquidTheme` surrounds this point of the composition.
fn local_liquid_themed() -> CompositionLocal<bool> {
    theme_local(|locals| &locals.themed, || false)
}

/// The look of segmented controls here: the one provided by
/// [`ProvideLiquidSegmentedStyle`], or the system one.
#[composable]
pub fn liquid_segmented_style() -> LiquidSegmentedStyle {
    local_liquid_segmented_style()
        .current()
        .unwrap_or_else(|| LiquidSegmentedStyle::system(&liquid_colors(), &liquid_typography()))
}

/// Gives the segmented controls in `content` the look of `style`.
#[composable]
pub fn ProvideLiquidSegmentedStyle(style: LiquidSegmentedStyle, content: impl FnOnce()) {
    CompositionLocalProvider(
        [local_liquid_segmented_style().provides(Some(style))],
        move || {
            content();
        },
    );
}

/// The active tint amount of glass surfaces, 50 percent outside a [`LiquidTheme`].
#[composable]
pub fn liquid_glass_tint_amount() -> GlassTintAmount {
    local_liquid_glass_tint_amount().current()
}

/// The active semantic palette (light defaults outside a [`LiquidTheme`]).
#[composable]
pub fn liquid_colors() -> LiquidColors {
    local_liquid_colors().current()
}

/// The active type ramp.
#[composable]
pub fn liquid_typography() -> LiquidTypography {
    local_liquid_typography().current()
}

/// Provides the Liquid design system (colors, typography) to `content`.
///
/// A system palette in `SchemeMode::Auto` follows the OS appearance live.
/// Both palette sources apply accessibility settings here. The resulting
/// palette also sets [`cranpose_ui::local_on_light_surface`] for text selection.
///
/// The outermost theme asks for system bar icons that show on its colors, when
/// its scheme or its custom palette fixes them. A theme of a part of the screen
/// leaves the bars alone. A [`cranpose_services::SystemBarAppearance`] of the
/// app wins over the theme.
#[composable]
pub fn LiquidTheme(spec: LiquidThemeSpec, content: impl FnOnce()) {
    cranpose_ui_graphics::runtime_shader_registry::LIQUID_GLASS.register();
    let options = cranpose_services::local_accessibility_options().current();
    let colors = spec.palette.colors(options);
    if !local_liquid_themed().current() {
        cranpose_services::ThemeSystemBarAppearance(spec.palette.system_bar_icons(&colors));
    }
    let typography = if options.bold_text {
        spec.typography.clone().bolder()
    } else {
        spec.typography.clone()
    };
    CompositionLocalProvider(
        [
            local_liquid_colors().provides(colors),
            local_liquid_typography().provides(typography),
            local_liquid_glass_tint_amount().provides(spec.glass_tint_amount),
            cranpose_ui::local_on_light_surface().provides(!colors.is_dark),
            local_liquid_themed().provides(true),
        ],
        move || {
            content();
        },
    );
}

#[cfg(test)]
#[path = "tests/theme_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "tests/theme_option_tests.rs"]
mod option_tests;
