//! Effect-agnostic, trusted-WGSL scoped backdrop region metadata contract for
//! host compositors.
//!
//! Applications describe backdrop sampling regions as ordered passes over
//! opaque trusted shader handles with bounded uniform blocks and sampling
//! margins, without embedding hardcoded glass or blur logic in the compositor.
//! Host compositors validate per-window metadata against per-client capability
//! limits, bypass compositing at zero cost for windows without active backdrop
//! regions, propagate lower-layer damage upward across sampling margins,
//! exclude protected surfaces unconditionally, and bound size-classed VRAM
//! scratch allocations per client.

mod metadata;
mod planner;

pub use metadata::{
    BackdropCapability, BackdropClientId, BackdropContractError, BackdropShaderPass,
    COMPOSITOR_BACKDROP_CONTRACT_VERSION, CompositorBackdropLimits, CompositorSurfaceId,
    DEFAULT_BACKDROP_SCRATCH_SIZE_CLASS_PX, DEFAULT_MAX_BACKDROP_CUMULATIVE_FOOTPRINT_PIXELS,
    DEFAULT_MAX_BACKDROP_PASSES, DEFAULT_MAX_BACKDROP_REGIONS_PER_WINDOW,
    DEFAULT_MAX_BACKDROP_SAMPLING_MARGIN_PX, DEFAULT_MAX_BACKDROP_SCRATCH_BYTES,
    DEFAULT_MAX_BACKDROP_UNIFORM_BYTES, ScopedBackdropRegion, TrustedBackdropShaderId,
    ValidatedWindowBackdrops, WindowBackdropMetadata,
};
pub use planner::{
    BackdropScratchClass, BackdropScratchLedger, CompositorBackdropPlan, CompositorSurfaceInput,
    PlannedBackdropPass, ProtectedBackdropPolicy, SurfaceScanoutMode, plan_compositor_backdrops,
};
