use std::{cell::RefCell, fmt::Debug, rc::Rc};

use cranpose_render_common::Renderer;
use cranpose_runtime_std::StdRuntime;
use cranpose_ui::{AppContext, text::AdvanceRounding};

use crate::AppShell;

pub(crate) fn wrap_root_content(content: impl FnMut() + 'static) -> Box<dyn FnMut()> {
    wrap_boxed_root_content(Rc::new(RefCell::new(content)))
}

#[inline(never)]
fn wrap_boxed_root_content(app_content: Rc<RefCell<dyn FnMut()>>) -> Box<dyn FnMut()> {
    Box::new(move || {
        let app_content = Rc::clone(&app_content);
        cranpose_ui::density::ProvideDensity(cranpose_ui::Density::from_host(), move || {
            cranpose_ui::widgets::PopupHost(move || {
                (app_content.borrow_mut())();
            });
        });
    })
}

pub(crate) struct ShellInitContext {
    pub(crate) runtime: StdRuntime,
    pub(crate) app_context: Rc<AppContext>,
    pub(crate) density: f32,
}

// The scale a new shell starts at: a density alone, or a density with a
// font scale.
#[derive(Clone, Copy)]
pub(crate) enum InitialScale {
    Density(f32),
    Display(DisplayScale),
}

impl ShellInitContext {
    pub(crate) fn new(scale: InitialScale) -> Self {
        let runtime = StdRuntime::new();
        let (app_context, density) = match scale {
            InitialScale::Density(density) => (
                AppContext::new_with_density(density, Some(runtime.runtime_handle())),
                density,
            ),
            InitialScale::Display(scale) => {
                let app_context = AppContext::new_with_display_scale(
                    scale.density,
                    scale.font_scale,
                    Some(runtime.runtime_handle()),
                );
                app_context.set_static_text_advances(scale.static_text_advances);
                (app_context, scale.density)
            }
        };
        Self {
            runtime,
            app_context,
            density,
        }
    }
}

/// Initial display density and font scale installed on a shell before its
/// first composition.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DisplayScale {
    /// Logical pixels per density-independent pixel.
    pub density: f32,
    /// Conversion from scale-independent pixels (`Sp`) to density-independent
    /// pixels (`Dp`).
    pub font_scale: cranpose_ui::FontScaleCurve,
    /// Which advances of text that does not move round to whole pixels, as
    /// the platform's own text does.
    pub static_text_advances: AdvanceRounding,
}

impl DisplayScale {
    /// Creates a display scale from `density` and a linear `font_scale`
    /// multiplier.
    pub fn linear(density: f32, font_scale: f32) -> Self {
        Self {
            density,
            font_scale: cranpose_ui::FontScaleCurve::linear(font_scale),
            static_text_advances: AdvanceRounding::None,
        }
    }

    /// Creates a display scale from `density` and a platform font-scale curve.
    pub const fn with_curve(density: f32, font_scale: cranpose_ui::FontScaleCurve) -> Self {
        Self {
            density,
            font_scale,
            static_text_advances: AdvanceRounding::None,
        }
    }

    /// This scale with the advances of text that does not move rounded as
    /// `advances` says.
    pub const fn with_static_text_advances(self, advances: AdvanceRounding) -> Self {
        Self {
            static_text_advances: advances,
            ..self
        }
    }
}

#[expect(clippy::multiple_inherent_impl, reason = "one file per shell concern")]
impl<R> AppShell<R>
where
    R: Renderer,
    R::Error: Debug,
{
    /// A shell that lays out `viewport` with both `scale.density` and
    /// `scale.font_scale` active during the initial composition and layout.
    pub fn new_with_display_scale(
        renderer: R,
        root_key: cranpose_core::Key,
        content: impl FnMut() + 'static,
        buffer_size: (u32, u32),
        viewport: (f32, f32),
        scale: DisplayScale,
    ) -> Self {
        Self::new_with_context(
            renderer,
            root_key,
            wrap_root_content(content),
            buffer_size,
            viewport,
            InitialScale::Display(scale),
        )
    }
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
        self.set_font_scale_curve(cranpose_ui::FontScaleCurve::linear(font_scale));
    }

    /// Reports the system font scale together with the conversion behind it.
    ///
    /// See [`cranpose_ui::font_scale`]: above a threshold setting Android
    /// resolves a size in `Sp` through a piecewise-linear table rather than by
    /// multiplying, so a host that can read that table hands it over here and
    /// every `Sp` in the app resolves the way the platform's own text does.
    pub fn set_font_scale_curve(&mut self, curve: cranpose_ui::FontScaleCurve) {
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
