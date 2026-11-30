use std::fmt::Debug;

use cranpose_render_common::Renderer;
use cranpose_ui::FontScaleCurve;

use crate::AppShell;

/// The display scale a shell starts at: pixel density and the platform's
/// conversion from `Sp` to `Dp`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DisplayScale {
    /// Physical pixels per density-independent pixel.
    pub density: f32,
    /// The platform's conversion from `Sp` to `Dp`.
    pub font_scale: FontScaleCurve,
}

impl DisplayScale {
    /// A scale at `density` with a linear font scale of `1.0`.
    pub const fn density(density: f32) -> Self {
        Self {
            density,
            font_scale: FontScaleCurve::linear(1.0),
        }
    }

    /// A scale at `density` with a linear `font_scale` multiplier.
    pub const fn linear(density: f32, font_scale: f32) -> Self {
        Self {
            density,
            font_scale: FontScaleCurve::linear(font_scale),
        }
    }

    /// A scale at `density` with the platform's `font_scale` curve.
    pub const fn new(density: f32, font_scale: FontScaleCurve) -> Self {
        Self {
            density,
            font_scale,
        }
    }
}

#[expect(clippy::multiple_inherent_impl, reason = "one file per shell concern")]
impl<R> AppShell<R>
where
    R: Renderer,
    R::Error: Debug,
{
    /// Lays the composition out at `density` from now on, and has the primary
    /// renderer draw at that root scale.
    pub fn set_density(&mut self, density: f32) {
        self.surfaces[0].renderer.set_root_scale(density);
        let changed = self.app.app_context.enter(|| {
            let previous = cranpose_ui::current_density().to_bits();
            cranpose_ui::set_density(density);
            previous != cranpose_ui::current_density().to_bits()
        });
        if changed {
            self.request_root_render();
        }
    }

    /// Reports the system font scale the platform is showing text at.
    ///
    /// Hosts call this at startup and on every configuration change. Sizes in
    /// `Sp` follow it, sizes in `Dp` do not, which is what lets an app grow its
    /// text with the user's setting while its layout stays where it was.
    ///
    /// This takes the setting as a plain multiplier. A host whose platform
    /// converts `Sp` through a table of its own — Android 14 and up does — calls
    /// [`AppShell::set_font_scale_curve`] with what the platform answered
    /// instead, because the multiplication is not what that platform does.
    pub fn set_font_scale(&mut self, font_scale: f32) {
        self.set_font_scale_curve(FontScaleCurve::linear(font_scale));
    }

    /// Reports the system font scale together with the conversion behind it.
    ///
    /// See [`cranpose_ui::font_scale`]: above a threshold setting Android
    /// resolves a size in `Sp` through a piecewise-linear table rather than by
    /// multiplying, so a host that can read that table hands it over here and
    /// every `Sp` in the app resolves the way the platform's own text does.
    pub fn set_font_scale_curve(&mut self, curve: FontScaleCurve) {
        let changed = self.app.app_context.enter(|| {
            let previous = cranpose_ui::current_font_scale_curve();
            cranpose_ui::set_font_scale_curve(curve);
            previous != cranpose_ui::current_font_scale_curve()
        });
        if changed {
            self.request_root_render();
        }
    }
}
