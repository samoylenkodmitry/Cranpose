use std::rc::Rc;

use cranpose_core::RuntimeHandle;

use super::{AppContext, current_app_context, require_current_app_context, with_render_state};

#[expect(clippy::multiple_inherent_impl, reason = "one file per concern")]
impl AppContext {
    /// Creates an application context at default density 1.0 and font scale 1.0.
    pub fn new() -> Rc<Self> {
        Self::new_with_density(1.0, None)
    }

    /// Creates an application context at `density` and default font scale 1.0.
    pub fn new_with_density(density: f32, runtime: Option<RuntimeHandle>) -> Rc<Self> {
        Self::new_inner(density, runtime)
    }

    /// Creates an application context with both the host's display density and
    /// its initial font scale curve installed before the first composition.
    pub fn new_with_display_scale(
        density: f32,
        font_scale: crate::font_scale::FontScaleCurve,
        runtime: Option<RuntimeHandle>,
    ) -> Rc<Self> {
        let context = Self::new_inner(density, runtime);
        let curve = normalize_font_scale_curve(font_scale);
        context.state.font_scale.set(curve);
        context.state.font_scale_identity.set(curve.is_identity());
        context
            .state
            .text_scale_fingerprint
            .set(text_scale_fingerprint(
                context.state.density_bits.get(),
                curve,
            ));
        context
    }
}

pub(super) fn default_text_scale(density_bits: u32) -> (crate::font_scale::FontScaleCurve, u32) {
    let curve = crate::font_scale::FontScaleCurve::linear(1.0);
    (curve, text_scale_fingerprint(density_bits, curve))
}

pub(super) fn text_scale_fingerprint(
    density_bits: u32,
    curve: crate::font_scale::FontScaleCurve,
) -> u32 {
    density_bits.wrapping_mul(16_777_619) ^ curve.fingerprint()
}

pub(super) fn normalize_density(density: f32) -> f32 {
    if density.is_finite() && density > 0.0 {
        density
    } else {
        1.0
    }
}

fn normalize_font_scale(scale: f32) -> f32 {
    if scale.is_finite() && scale > 0.0 {
        scale.clamp(MIN_FONT_SCALE, MAX_FONT_SCALE)
    } else {
        1.0
    }
}

/// Smallest system font scale honoured; below this, text stops being readable
/// as text.
pub const MIN_FONT_SCALE: f32 = 0.5;
/// Largest system font scale honoured. Android's own accessibility slider tops
/// out at 2.0.
pub const MAX_FONT_SCALE: f32 = 3.0;

/// Returns the current density scale factor (logical px per dp).
pub fn current_density() -> f32 {
    with_render_state(|state| f32::from_bits(state.density_bits.get()))
}

/// Updates the current density scale factor.
///
/// This triggers a global layout invalidation when the value changes because
/// density impacts layout, text measurement, and input thresholds.
pub fn set_density(density: f32) {
    let normalized = normalize_density(density);
    let new_bits = normalized.to_bits();
    with_render_state(|state| {
        let old_bits = state.density_bits.replace(new_bits);
        if old_bits != new_bits {
            state
                .text_scale_fingerprint
                .set(text_scale_fingerprint(new_bits, state.font_scale.get()));
            state.layout_invalidated.set(true);
        }
    });
}

/// Returns the system font scale — the multiplier the user chose in the
/// platform's font-size setting, `1.0` when they left it alone.
///
/// This is the setting `Sp` is defined against, so text follows it while
/// everything measured in `Dp` does not. A platform that does not report one
/// leaves it at `1.0`.
///
/// It is the number to *report*, not the number to multiply by: what a size in
/// `Sp` comes to is [`scale_sp`], and on Android 14 and up the two are not the
/// same arithmetic. See [`crate::font_scale`].
pub fn current_font_scale() -> f32 {
    current_font_scale_curve().scale()
}

/// Returns the conversion the platform performs for a size in `Sp`.
///
/// The setting is not a multiplier on every platform — see
/// [`crate::font_scale`] — so this, and not [`current_font_scale`], is what a
/// size in `Sp` is resolved through. The scalar remains the thing to *report*.
pub fn current_font_scale_curve() -> crate::font_scale::FontScaleCurve {
    with_render_state(|state| state.font_scale.get())
}

/// The current app context's density and font scale curve, read through one
/// lookup of the context, or `None` outside a context.
pub(crate) fn current_host_density() -> Option<(f32, crate::font_scale::FontScaleCurve)> {
    current_app_context().map(|context| {
        (
            f32::from_bits(context.state.density_bits.get()),
            context.state.font_scale.get(),
        )
    })
}

#[cold]
#[inline(never)]
pub(super) fn prune_app_context_stack(
    state: &crate::thread_state::UiThreadState,
) -> Option<Rc<AppContext>> {
    let mut stack = state.app_context_stack.borrow_mut();
    while let Some(context) = stack.last() {
        if let Some(context) = context.upgrade() {
            return Some(context);
        }
        stack.pop();
    }
    None
}

// What a prepared text layout is valid for: the text service's generation
// and the display density + font scale curve's fingerprint, read in one app
// context access.
pub(crate) fn text_layout_stamp() -> (u64, u32) {
    let context = require_current_app_context("text layout stamp access");
    (
        context.text.generation(),
        context.state.text_scale_fingerprint.get(),
    )
}

pub(crate) fn with_text_service_and_host_density<R>(
    f: impl FnOnce(&crate::text::measure::TextService, (f32, crate::font_scale::FontScaleCurve)) -> R,
) -> R {
    let context = require_current_app_context("text service access");
    context.text.pay_owed_pass();
    let density = (
        f32::from_bits(context.state.density_bits.get()),
        context.state.font_scale.get(),
    );
    f(&context.text, density)
}

/// A size in scale-independent pixels, in dp, through the running app's curve.
pub fn scale_sp(sp: f32) -> f32 {
    current_font_scale_curve().sp_to_dp(sp)
}

/// Updates the system font scale, taking it as a plain multiplier.
///
/// Hosts call this when the platform reports the setting, and again whenever it
/// changes while the app is running — on Android that is a configuration
/// change, which arrives without the process restarting. Like density it
/// invalidates layout, because every `Sp` size on screen has just changed.
///
/// A host whose platform converts `Sp` through a table of its own calls
/// [`set_font_scale_curve`] instead.
pub fn set_font_scale(scale: f32) {
    set_font_scale_curve(crate::font_scale::FontScaleCurve::linear(scale));
}

pub(super) fn normalize_font_scale_curve(
    curve: crate::font_scale::FontScaleCurve,
) -> crate::font_scale::FontScaleCurve {
    let normalized = normalize_font_scale(curve.scale());
    if (normalized - curve.scale()).abs() <= f32::EPSILON {
        curve
    } else {
        crate::font_scale::FontScaleCurve::linear(normalized)
    }
}

/// Updates the system font scale and the conversion behind it.
///
/// Hosts that can read the platform's real `Sp` conversion call this instead of
/// [`set_font_scale`], which is the same thing with no table behind it. A curve
/// whose scale is not a value a platform could report is refused the same way a
/// bare scalar is, and refusing it drops the table with it: knots sampled at a
/// scale that was rejected describe a conversion the app is not going to use.
pub fn set_font_scale_curve(curve: crate::font_scale::FontScaleCurve) {
    let curve = normalize_font_scale_curve(curve);
    with_render_state(|state| {
        if state.font_scale.get() != curve {
            state.font_scale.set(curve);
            state.font_scale_identity.set(curve.is_identity());
            state
                .text_scale_fingerprint
                .set(text_scale_fingerprint(state.density_bits.get(), curve));
            state.layout_invalidated.set(true);
        }
    });
}
