//! Integral layout, the way Compose does it.
//!
//! Cranpose's layout is continuous: [`Constraints`](cranpose_ui_layout::Constraints)
//! is four `f32`, a child is placed at an `f32` offset, and nothing in
//! `cranpose-ui-layout` rounds. Compose's is integral — `Dp.roundToPx()` turns
//! every padding, minimum size and spacing into an `Int` before anything is
//! measured, and `Placeable.placeAt` takes an `IntOffset`.
//!
//! That difference is not cosmetic. Half a pixel of drift moves a line of
//! text's antialiasing onto the next row, and it puts a soft edge everywhere
//! the Compose build draws a crisp one. A widget that must draw a crisp edge
//! therefore rounds its own sizes and offsets through [`Density`] rather than
//! trusting the ambient float arithmetic. The Wear widgets do this throughout;
//! the rest of the library does not, which is where a soft edge still comes
//! from.
//!
//! One length unit runs through all of it: a Cranpose layout point is a dp.
//! `Density` converts to and from device pixels and does the rounding on
//! the pixel side, which is the only side where rounding means anything.

use cranpose_core::{CompositionLocalProvider, StaticCompositionLocal, staticCompositionLocalOf};
use cranpose_ui_layout::{ceil_to_grid, round_to_grid};

use crate::font_scale::FontScaleCurve;

/// The device pixel grid a layout measures against: how many device pixels
/// a layout point is worth, and how the platform converts a text size.
///
/// This is Compose's `Density`, and [`local_density`] is its `LocalDensity`.
///
/// Read it in a composable through [`density`], which reads the composition
/// local rather than process-wide state, so a subtree can be given its own
/// density. Tests and goldens construct one directly so a measurement does
/// not depend on the machine it runs on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Density {
    density: f32,
    font_scale: FontScaleCurve,
}

impl Density {
    pub(crate) const DEFAULT: Self = Self {
        density: 1.0,
        font_scale: FontScaleCurve::linear(1.0),
    };

    /// The grid the host installed on this shell.
    ///
    /// This is the composition local's default, not the way a composable should
    /// read the density -- use [`density`] for that, so a subtree provided its
    /// own grid is honoured.
    pub fn from_host() -> Self {
        crate::render_state::current_host_density()
            .map_or_else(Self::default, |(density, curve)| {
                Self::with_curve(density, curve)
            })
    }

    /// A grid stated outright, for a test or a golden. The setting is taken as
    /// a plain multiplier, which is what it is wherever the platform reports no
    /// conversion of its own.
    pub fn new(density: f32, font_scale: f32) -> Self {
        let font_scale = if font_scale.is_finite() && font_scale > 0.0 {
            font_scale
        } else {
            1.0
        };
        Self::with_curve(density, FontScaleCurve::linear(font_scale))
    }

    /// A grid whose text size follows the platform's own `Sp` conversion rather
    /// than a multiplier. See [`crate::font_scale`].
    pub fn with_curve(density: f32, font_scale: FontScaleCurve) -> Self {
        Self {
            density: if density.is_finite() && density > 0.0 {
                density
            } else {
                1.0
            },
            font_scale,
        }
    }

    /// Device pixels per layout point.
    pub fn density(self) -> f32 {
        self.density
    }

    /// The user's text size setting.
    pub fn font_scale(self) -> f32 {
        self.font_scale.scale()
    }

    /// The conversion the platform performs for a size in `Sp`.
    pub fn font_scale_curve(self) -> FontScaleCurve {
        self.font_scale
    }

    /// `Dp.roundToPx()`, expressed back in points: a dp length snapped to the
    /// whole device pixel Compose would give it.
    pub fn dp(self, value: f32) -> f32 {
        round_to_grid(value, self.density)
    }

    /// A text size in scale-independent pixels, snapped the same way.
    ///
    /// Anything that must not move when the user changes their text size is
    /// measured with [`Density::dp`] instead — that is the whole difference
    /// between the two.
    pub fn sp(self, value: f32) -> f32 {
        self.dp(self.font_scale.sp_to_dp(value))
    }

    /// A length snapped to the nearest whole device pixel, exact halves up.
    pub fn round(self, value: f32) -> f32 {
        round_to_grid(value, self.density)
    }

    /// A length snapped down to a whole device pixel.
    pub fn floor(self, value: f32) -> f32 {
        if value.is_finite() {
            (value * self.density).floor() / self.density
        } else {
            value
        }
    }

    /// A length snapped up to a whole device pixel.
    ///
    /// This is what a line box does with its own height, and what a container
    /// does with a content size it must not clip.
    pub fn ceil(self, value: f32) -> f32 {
        ceil_to_grid(value, self.density)
    }

    /// Points to device pixels.
    pub fn to_px(self, points: f32) -> f32 {
        points * self.density
    }

    /// Centres `content` in `available` the way Compose does: on a whole pixel.
    ///
    /// `Arrangement.Center` measures every child in whole pixels and rounds the
    /// leading gap before placing any of them, so a column whose content is an
    /// odd number of pixels tall starts on a pixel boundary rather than across
    /// one. Halving in floats instead is the single easiest way to soften every
    /// edge in a row.
    pub fn centre(self, available: f32, content: f32) -> f32 {
        cranpose_ui_layout::bias_offset(0.0, available, content, self.density)
    }
}

impl Default for Density {
    fn default() -> Self {
        Self::new(1.0, 1.0)
    }
}

pub(crate) const DEFAULT_DENSITY_ID: u16 = 0;
const SCALE_ID_OVERFLOW: u16 = u16::MAX;
const COMMON_SCALES: [f32; 8] = [1.0, 2.0, 3.0, 1.5, 1.25, 2.625, 2.5, 1.75];
const COMMON_COUNT: u16 = 8;
const _: () = assert!(
    COMMON_SCALES.len() == COMMON_COUNT as usize,
    "COMMON_COUNT matches COMMON_SCALES"
);
const FAST_SLOT_0: u16 = COMMON_COUNT;
const FAST_SLOT_1: u16 = COMMON_COUNT + 1;
const EXTRA_BASE: u16 = COMMON_COUNT + 2;

#[inline]
fn common_scale_id(bits: u32) -> Option<u16> {
    const B0: u32 = COMMON_SCALES[0].to_bits();
    const B1: u32 = COMMON_SCALES[1].to_bits();
    const B2: u32 = COMMON_SCALES[2].to_bits();
    const B3: u32 = COMMON_SCALES[3].to_bits();
    const B4: u32 = COMMON_SCALES[4].to_bits();
    const B5: u32 = COMMON_SCALES[5].to_bits();
    const B6: u32 = COMMON_SCALES[6].to_bits();
    const B7: u32 = COMMON_SCALES[7].to_bits();
    match bits {
        B0 => Some(0),
        B1 => Some(1),
        B2 => Some(2),
        B3 => Some(3),
        B4 => Some(4),
        B5 => Some(5),
        B6 => Some(6),
        B7 => Some(7),
        _ => None,
    }
}

// Interns `density` into a `u16` so each `LayoutNode` avoids an `Rc<Density>`.
// The 8 common linear display scales resolve from a constant table with zero
// TLS traffic; other scales or non-linear font curves intern per thread.
#[inline]
pub(crate) fn intern_density(density: Density) -> u16 {
    match common_density_id(&density) {
        Some(id) => id,
        None => intern_other_density(density),
    }
}

#[inline]
pub(crate) fn common_density_id(density: &Density) -> Option<u16> {
    if !density.font_scale.is_default() {
        return None;
    }
    common_scale_id(density.density.to_bits())
}

#[inline]
pub(crate) fn density_by_id(id: u16) -> Density {
    if let Some(&scale) = COMMON_SCALES.get(usize::from(id)) {
        return Density {
            density: scale,
            font_scale: FontScaleCurve::linear(1.0),
        };
    }
    interned_density_by_id(id)
}

#[inline(never)]
fn intern_other_density(density: Density) -> u16 {
    crate::thread_state::with(|state| {
        for (slot_id, cell) in [FAST_SLOT_0, FAST_SLOT_1]
            .into_iter()
            .zip(state.node_densities_fast.iter())
        {
            match cell.get() {
                Some(existing) if existing == density => return slot_id,
                None => {
                    cell.set(Some(density));
                    return slot_id;
                }
                Some(_) => {}
            }
        }
        let mut extra = state.node_densities_extra.borrow_mut();
        if let Some(pos) = extra.iter().position(|existing| *existing == density) {
            return u16::try_from(pos + usize::from(EXTRA_BASE))
                .expect("interned density index fits in u16");
        }
        let id = u16::try_from(extra.len() + usize::from(EXTRA_BASE))
            .expect("a UI thread holds fewer than 65,535 distinct densities");
        extra.push(density);
        id
    })
}

#[inline(never)]
fn interned_density_by_id(id: u16) -> Density {
    crate::thread_state::with(|state| match id {
        FAST_SLOT_0 => state.node_densities_fast[0]
            .get()
            .expect("density fast slot 0 populated"),
        FAST_SLOT_1 => state.node_densities_fast[1]
            .get()
            .expect("density fast slot 1 populated"),
        other => state.node_densities_extra.borrow()[usize::from(other - EXTRA_BASE)],
    })
}

// Interns a coordinator-chain pixel scale into a `u16`. Common scales need no
// TLS access; overflows past 65,534 distinct scales return `SCALE_ID_OVERFLOW`,
// which never matches so `CoordinatorChain` safely re-walks.
#[inline]
pub(crate) fn intern_scale(scale: f32) -> u16 {
    let bits = scale.to_bits();
    if let Some(id) = common_scale_id(bits) {
        return id;
    }
    intern_other_scale(bits)
}

#[inline]
pub(crate) fn scale_matches(id: u16, scale: f32) -> bool {
    let bits = scale.to_bits();
    if let Some(&common) = COMMON_SCALES.get(usize::from(id)) {
        return common.to_bits() == bits;
    }
    scale_matches_interned(id, bits)
}

#[inline(never)]
fn intern_other_scale(bits: u32) -> u16 {
    if bits == 0 {
        return SCALE_ID_OVERFLOW;
    }
    crate::thread_state::with(|state| {
        for (slot_id, cell) in [FAST_SLOT_0, FAST_SLOT_1]
            .into_iter()
            .zip(state.chain_scales_fast.iter())
        {
            let existing = cell.get();
            if existing == bits {
                return slot_id;
            }
            if existing == 0 {
                cell.set(bits);
                return slot_id;
            }
        }
        let mut extra = state.chain_scales_extra.borrow_mut();
        if let Some(pos) = extra.iter().position(|existing| *existing == bits) {
            return u16::try_from(pos + usize::from(EXTRA_BASE))
                .expect("interned scale index fits in u16");
        }
        let Ok(id) = u16::try_from(extra.len() + usize::from(EXTRA_BASE)) else {
            return SCALE_ID_OVERFLOW;
        };
        if id == SCALE_ID_OVERFLOW {
            return SCALE_ID_OVERFLOW;
        }
        extra.push(bits);
        id
    })
}

#[inline(never)]
fn scale_matches_interned(id: u16, bits: u32) -> bool {
    if id == SCALE_ID_OVERFLOW {
        return false;
    }
    crate::thread_state::with(|state| match id {
        FAST_SLOT_0 => state.chain_scales_fast[0].get() == bits,
        FAST_SLOT_1 => state.chain_scales_fast[1].get() == bits,
        other => {
            state
                .chain_scales_extra
                .borrow()
                .get(usize::from(other - EXTRA_BASE))
                .copied()
                == Some(bits)
        }
    })
}

/// The production [`cranpose_ui_layout::MeasureScope`]: a grid captured at
/// composition time, carried through measurement.
///
/// `MeasurePolicy::measure` runs with this as its scope, the way Compose's
/// `MeasurePolicy.measure` runs with `MeasureScope` as its receiver. The grid
/// is the [`LayoutNode`](crate::widgets::nodes::LayoutNode)'s own
/// [`Density`] -- read at composition time by the `Layout` composable from
/// [`density`], not the host default -- so a subtree given a different grid
/// through [`ProvideDensity`] is measured on that grid.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DensityMeasureScope {
    density: Density,
}

impl DensityMeasureScope {
    /// Wraps a captured [`Density`] as a measurement scope.
    pub fn new(density: Density) -> Self {
        Self { density }
    }
}

impl cranpose_ui_layout::MeasureScope for DensityMeasureScope {
    fn density(&self) -> f32 {
        self.density.density()
    }

    fn font_scale(&self) -> f32 {
        self.density.font_scale()
    }
}

/// The [`StaticCompositionLocal`] carrying the device pixel grid.
///
/// Compose's `LocalDensity`, static as Compose's is: a read subscribes
/// nothing, and a provider given a different grid recomposes everything
/// under it. Its default is whatever grid the host installed on this shell,
/// so an application that never provides one still measures against the
/// real screen; providing one scopes a different grid to a subtree, which is
/// what a preview, a scaled container or a density-specific golden needs.
pub fn local_density() -> StaticCompositionLocal<Density> {
    crate::thread_state::with_environment(|locals| {
        locals
            .density
            .get_or_init(|| staticCompositionLocalOf(Density::from_host))
            .clone()
    })
}

/// The device pixel grid in force here.
pub fn density() -> Density {
    if matches!(cranpose_core::current_local_stack_stamp(), Some((0, _))) {
        return Density::from_host();
    }
    crate::thread_state::with_environment(|locals| {
        locals
            .density
            .get_or_init(|| staticCompositionLocalOf(Density::from_host))
            .current()
    })
}

/// Runs `content` on `density`.
///
/// Compose's `CompositionLocalProvider(LocalDensity provides ...)`. A preview, a
/// scaled container or a golden that must not depend on the machine it runs on
/// states its grid here instead of moving the whole shell onto it.
#[expect(non_snake_case, reason = "names follow Compose's casing")]
#[track_caller]
pub fn ProvideDensity(density: Density, content: impl FnOnce()) {
    CompositionLocalProvider([local_density().provides(density)], content);
}

#[cfg(test)]
#[path = "tests/density_tests.rs"]
mod tests;
