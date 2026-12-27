use arrayvec::ArrayVec;

use super::metadata::{
    BackdropCapability, BackdropClientId, BackdropContractError, BackdropShaderPass,
    CompositorBackdropLimits, CompositorSurfaceId, DEFAULT_MAX_BACKDROP_PASSES,
    WindowBackdropMetadata,
};
use crate::{Color, CornerRadii, Point, Rect, float::is_finite_positive};

const BYTES_PER_RGBA8_PIXEL: u64 = 4;

/// Policy describing how a compositor substitutes pixels belonging to a
/// protected surface (such as DRM video or secure password prompts) before
/// handing a captured backdrop to an upper client's shader.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ProtectedBackdropPolicy {
    /// Overwrites every protected exclusion rectangle in the captured backdrop
    /// with a solid opaque substitute color before shader execution.
    SubstituteColor(Color),
}

impl Default for ProtectedBackdropPolicy {
    fn default() -> Self {
        Self::SubstituteColor(Color::BLACK)
    }
}

/// Size-classed VRAM scratch allocation dimensions for one backdrop capture,
/// rounded up to the compositor's size-class quantum to maximize pool reuse.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct BackdropScratchClass {
    /// Width of the pooled scratch texture, in pixels.
    pub width: u32,
    /// Height of the pooled scratch texture, in pixels.
    pub height: u32,
}

impl BackdropScratchClass {
    /// Computes the size-classed dimensions covering `capture_rect`, rounding
    /// up to multiples of `quantum_px` (minimum 1 pixel).
    pub fn for_rect(capture_rect: Rect, quantum_px: u32) -> Self {
        let quantum = quantum_px.max(1);
        let raw_w = ceil_positive_u32(capture_rect.width);
        let raw_h = ceil_positive_u32(capture_rect.height);
        Self {
            width: round_up_to_multiple(raw_w, quantum),
            height: round_up_to_multiple(raw_h, quantum),
        }
    }

    /// Returns the RGBA8 VRAM footprint of this scratch texture, in bytes.
    pub const fn bytes(self) -> u64 {
        (self.width as u64)
            .saturating_mul(self.height as u64)
            .saturating_mul(BYTES_PER_RGBA8_PIXEL)
    }
}

/// Tracks per-client size-classed VRAM scratch reservations across compositor
/// frames so caps are enforced per client and 100% of a dead client's scratch
/// memory can be reclaimed deterministically.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BackdropScratchLedger {
    clients: Vec<(BackdropClientId, u64)>,
}

impl BackdropScratchLedger {
    /// Creates an empty scratch ledger with zero bytes reserved.
    pub const fn new() -> Self {
        Self {
            clients: Vec::new(),
        }
    }

    /// Returns the scratch bytes currently reserved for `client_id`.
    pub fn reserved_bytes(&self, client_id: BackdropClientId) -> u64 {
        self.clients
            .iter()
            .find(|(id, _)| *id == client_id)
            .map_or(0, |(_, bytes)| *bytes)
    }

    /// Returns total scratch bytes reserved across all active clients.
    pub fn total_reserved_bytes(&self) -> u64 {
        self.clients
            .iter()
            .fold(0_u64, |acc, (_, bytes)| acc.saturating_add(*bytes))
    }

    /// Replaces `client_id`'s reservation with `bytes`, failing without mutating
    /// existing state if `bytes > max_bytes`.
    pub fn reserve_client(
        &mut self,
        client_id: BackdropClientId,
        bytes: u64,
        max_bytes: u64,
    ) -> Result<(), BackdropContractError> {
        if bytes > max_bytes {
            return Err(BackdropContractError::ScratchBudgetExceeded { bytes, max_bytes });
        }
        if bytes == 0 {
            let _reclaimed = self.reclaim_client(client_id);
            return Ok(());
        }
        if let Some((_, slot)) = self.clients.iter_mut().find(|(id, _)| *id == client_id) {
            *slot = bytes;
        } else {
            self.clients.push((client_id, bytes));
        }
        Ok(())
    }

    /// Reclaims all scratch bytes owned by `client_id` (for example on process
    /// death or window destruction) and returns the number of bytes freed.
    pub fn reclaim_client(&mut self, client_id: BackdropClientId) -> u64 {
        let Some(index) = self.clients.iter().position(|(id, _)| *id == client_id) else {
            return 0;
        };
        self.clients.swap_remove(index).1
    }
}

/// One surface in the compositor's bottom-to-top stacking order.
#[derive(Clone, Copy, Debug)]
pub struct CompositorSurfaceInput<'a> {
    /// Surface identifier.
    pub surface_id: CompositorSurfaceId,
    /// Owning client process identifier.
    pub client_id: BackdropClientId,
    /// Surface placement in display physical pixels.
    pub bounds: Rect,
    /// Whether this surface holds protected content (DRM, password prompt, or
    /// secure media) that upper backdrop shaders must never sample.
    pub protected: bool,
    /// Per-client capability grant and resource limits.
    pub capability: BackdropCapability,
    /// Client-published scoped backdrop metadata for this surface.
    pub backdrop: &'a WindowBackdropMetadata,
    /// Display-space damage rects reported by this surface for the current frame.
    pub damage: &'a [Rect],
}

/// How the host compositor should scan out or composite a surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SurfaceScanoutMode {
    /// Zero-cost bypass: the surface has no active backdrop regions and remains
    /// eligible for direct scanout with zero scratch allocation.
    DirectScanoutBypass,
    /// The surface participates in scoped backdrop compositing for `region_count`
    /// validated regions.
    CompositedBackdrop {
        /// Number of active backdrop regions scheduled for this surface.
        region_count: usize,
    },
}

/// One validated, ordered backdrop execution step in compositor display space.
#[derive(Clone, Debug, PartialEq)]
pub struct PlannedBackdropPass {
    /// Owning surface identifier.
    pub surface_id: CompositorSurfaceId,
    /// Owning client identifier.
    pub client_id: BackdropClientId,
    /// Index of the region in the surface's [`WindowBackdropMetadata::regions`].
    pub region_index: usize,
    /// Compositor-space destination rect, clipped to the owning surface and display.
    pub region_bounds: Rect,
    /// Compositor-space capture rect expanded by cumulative sampling margin and
    /// clipped to the display bounds.
    pub capture_rect: Rect,
    /// Rounded corner radii for compositing the output.
    pub corner_radii: CornerRadii,
    /// Final composite opacity in `[0.0, 1.0]`.
    pub alpha: f32,
    /// Ordered trusted-WGSL shader passes (`1..=4`).
    pub passes: ArrayVec<BackdropShaderPass, DEFAULT_MAX_BACKDROP_PASSES>,
    /// Display-space rectangles of every protected surface beneath this surface
    /// that intersects `capture_rect`; the compositor must substitute these
    /// rectangles before sampling.
    pub protected_exclusions: Vec<Rect>,
    /// Size-classed VRAM scratch allocation covering `capture_rect`.
    pub scratch_class: BackdropScratchClass,
    /// Whether lower-layer damage (or this surface's own damage) intersected
    /// `capture_rect` and requires re-executing the backdrop pass.
    pub dirty: bool,
}

/// Result of planning bottom-to-top scoped backdrop execution for one display frame.
#[derive(Clone, Debug, PartialEq)]
pub struct CompositorBackdropPlan {
    /// Scanout mode chosen for every surface in input bottom-to-top order.
    pub surface_modes: Vec<(CompositorSurfaceId, SurfaceScanoutMode)>,
    /// Ordered bottom-to-top backdrop steps; empty when every surface bypasses.
    pub steps: Vec<PlannedBackdropPass>,
    /// Display-space damage rectangles after upward propagation across backdrop
    /// sampling margins.
    pub propagated_damage: Vec<Rect>,
    /// Total VRAM scratch bytes required across all active steps in this plan.
    pub total_scratch_bytes: u64,
}

impl CompositorBackdropPlan {
    /// Returns `true` when no backdrop passes are scheduled (zero-cost bypass).
    pub fn is_bypass(&self) -> bool {
        self.steps.is_empty()
    }
}

/// Plans bottom-to-top scoped backdrop execution across `surfaces_bottom_to_top`
/// inside `display_bounds`.
///
/// Guarantees:
/// - Windows with empty backdrop metadata (or zero clipped regions) bypass at
///   zero cost ([`SurfaceScanoutMode::DirectScanoutBypass`]) and reserve zero
///   scratch bytes.
/// - Every protected surface beneath a backdrop region whose expanded
///   `capture_rect` overlaps it is recorded in
///   [`PlannedBackdropPass::protected_exclusions`].
/// - Damage below a backdrop region that intersects its expanded `capture_rect`
///   marks the pass dirty and propagates `region_bounds` upward into active
///   damage for stacked translucent surfaces above it.
/// - Per-client size-classed VRAM scratch budgets are checked atomically before
///   updating `scratch`, so a rejected client leaks zero bytes.
pub fn plan_compositor_backdrops(
    display_bounds: Rect,
    surfaces_bottom_to_top: &[CompositorSurfaceInput<'_>],
    scratch: &mut BackdropScratchLedger,
) -> Result<CompositorBackdropPlan, BackdropContractError> {
    let mut surface_modes = Vec::with_capacity(surfaces_bottom_to_top.len());
    let mut steps = Vec::new();
    let mut protected_below: Vec<Rect> = Vec::new();
    let mut active_damage: Vec<Rect> = Vec::new();
    let mut client_scratch: Vec<(BackdropClientId, u64, u64)> = Vec::new();
    let mut total_scratch_bytes: u64 = 0;

    for surface in surfaces_bottom_to_top {
        let validated = surface.backdrop.validate(surface.capability)?;
        for &rect in surface.damage {
            if let Some(clipped) = rect.intersect(display_bounds) {
                active_damage.push(clipped);
            }
        }
        if validated.direct_scanout_bypass {
            surface_modes.push((surface.surface_id, SurfaceScanoutMode::DirectScanoutBypass));
            ensure_client_tracked(&mut client_scratch, surface.client_id);
            if surface.protected
                && let Some(clipped) = surface.bounds.intersect(display_bounds)
            {
                protected_below.push(clipped);
            }
            continue;
        }
        let BackdropCapability::Granted(limits) = surface.capability else {
            return Err(BackdropContractError::CapabilityDenied);
        };
        let planned = plan_surface_regions(
            display_bounds,
            surface,
            limits,
            &protected_below,
            &mut active_damage,
            &mut steps,
        );
        if planned.region_count == 0 {
            surface_modes.push((surface.surface_id, SurfaceScanoutMode::DirectScanoutBypass));
            ensure_client_tracked(&mut client_scratch, surface.client_id);
        } else {
            accumulate_client_scratch(
                &mut client_scratch,
                surface.client_id,
                planned.scratch_bytes,
                limits.max_scratch_bytes,
            )?;
            total_scratch_bytes = total_scratch_bytes.saturating_add(planned.scratch_bytes);
            surface_modes.push((
                surface.surface_id,
                SurfaceScanoutMode::CompositedBackdrop {
                    region_count: planned.region_count,
                },
            ));
        }
        if surface.protected
            && let Some(clipped) = surface.bounds.intersect(display_bounds)
        {
            protected_below.push(clipped);
        }
    }

    for &(client_id, bytes, max_bytes) in &client_scratch {
        scratch.reserve_client(client_id, bytes, max_bytes)?;
    }

    Ok(CompositorBackdropPlan {
        surface_modes,
        steps,
        propagated_damage: active_damage,
        total_scratch_bytes,
    })
}

struct SurfacePlanSummary {
    region_count: usize,
    scratch_bytes: u64,
}

fn plan_surface_regions(
    display_bounds: Rect,
    surface: &CompositorSurfaceInput<'_>,
    limits: CompositorBackdropLimits,
    protected_below: &[Rect],
    active_damage: &mut Vec<Rect>,
    steps: &mut Vec<PlannedBackdropPass>,
) -> SurfacePlanSummary {
    let origin = Point::new(surface.bounds.x, surface.bounds.y);
    let mut region_count = 0;
    let mut scratch_bytes: u64 = 0;

    for (region_index, region) in surface.backdrop.regions.iter().enumerate() {
        let placed = region.bounds.translate(origin.x, origin.y);
        let Some(region_bounds) = placed
            .intersect(surface.bounds)
            .and_then(|rect| rect.intersect(display_bounds))
        else {
            continue;
        };
        let Some(capture_rect) = region
            .expanded_capture_rect(origin)
            .intersect(display_bounds)
        else {
            continue;
        };
        let protected_exclusions: Vec<Rect> = protected_below
            .iter()
            .filter_map(|&protected| protected.intersect(capture_rect))
            .collect();
        let dirty = active_damage
            .iter()
            .any(|&damage| damage.intersect(capture_rect).is_some());
        if dirty {
            active_damage.push(region_bounds);
        }
        let scratch_class =
            BackdropScratchClass::for_rect(capture_rect, limits.scratch_size_class_px);
        let region_bytes = scratch_class.bytes();
        scratch_bytes = scratch_bytes.saturating_add(region_bytes);
        region_count += 1;
        steps.push(PlannedBackdropPass {
            surface_id: surface.surface_id,
            client_id: surface.client_id,
            region_index,
            region_bounds,
            capture_rect,
            corner_radii: region.corner_radii,
            alpha: region.alpha,
            passes: region.passes.clone(),
            protected_exclusions,
            scratch_class,
            dirty,
        });
    }

    SurfacePlanSummary {
        region_count,
        scratch_bytes,
    }
}

fn ensure_client_tracked(
    ledger: &mut Vec<(BackdropClientId, u64, u64)>,
    client_id: BackdropClientId,
) {
    if !ledger.iter().any(|(id, _, _)| *id == client_id) {
        ledger.push((client_id, 0, u64::MAX));
    }
}

fn accumulate_client_scratch(
    ledger: &mut Vec<(BackdropClientId, u64, u64)>,
    client_id: BackdropClientId,
    added_bytes: u64,
    max_bytes: u64,
) -> Result<(), BackdropContractError> {
    if let Some((_, bytes, limit)) = ledger.iter_mut().find(|(id, _, _)| *id == client_id) {
        let tight_limit = (*limit).min(max_bytes);
        let next = bytes.saturating_add(added_bytes);
        if next > tight_limit {
            return Err(BackdropContractError::ScratchBudgetExceeded {
                bytes: next,
                max_bytes: tight_limit,
            });
        }
        *bytes = next;
        *limit = tight_limit;
    } else {
        if added_bytes > max_bytes {
            return Err(BackdropContractError::ScratchBudgetExceeded {
                bytes: added_bytes,
                max_bytes,
            });
        }
        ledger.push((client_id, added_bytes, max_bytes));
    }
    Ok(())
}

fn ceil_positive_u32(value: f32) -> u32 {
    if !is_finite_positive(value) {
        return 1;
    }
    let ceiled = value.ceil().min(65_536.0);
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "value is finite, positive, ceiled, and <= 65_536"
    )]
    {
        (ceiled as u32).max(1)
    }
}

const fn round_up_to_multiple(value: u32, quantum: u32) -> u32 {
    let rem = value % quantum;
    if rem == 0 {
        value
    } else {
        value.saturating_add(quantum - rem)
    }
}
