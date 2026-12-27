use arrayvec::ArrayVec;
use thiserror::Error;

use crate::{CornerRadii, Point, Rect, RenderEffect, RuntimeShader, float::is_finite_positive};

/// Wire and ABI version of the compositor scoped backdrop metadata contract.
pub const COMPOSITOR_BACKDROP_CONTRACT_VERSION: u32 = 1;

/// Default hard cap on shader passes inside a single scoped backdrop region.
pub const DEFAULT_MAX_BACKDROP_PASSES: usize = 4;

/// Default hard cap on cumulative backdrop sampling margin, in physical pixels.
pub const DEFAULT_MAX_BACKDROP_SAMPLING_MARGIN_PX: u16 = 64;

/// Default hard cap on per-pass uniform payload size, in bytes.
pub const DEFAULT_MAX_BACKDROP_UNIFORM_BYTES: usize = 256;

/// Default maximum number of scoped backdrop regions accepted for one window.
pub const DEFAULT_MAX_BACKDROP_REGIONS_PER_WINDOW: u16 = 16;

/// Default alignment quantum for size-classed VRAM scratch textures, in pixels.
pub const DEFAULT_BACKDROP_SCRATCH_SIZE_CLASS_PX: u32 = 64;

/// Default cap on cumulative backdrop footprint per window, in physical pixels
/// (four 1920x1080 frames).
pub const DEFAULT_MAX_BACKDROP_CUMULATIVE_FOOTPRINT_PIXELS: u64 = 4 * 1920 * 1080;

/// Default per-client cap on size-classed VRAM scratch memory, in bytes (64 MiB).
pub const DEFAULT_MAX_BACKDROP_SCRATCH_BYTES: u64 = 64 * 1024 * 1024;

/// Opaque identifier of a surface managed by the host compositor.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct CompositorSurfaceId(pub u64);

/// Opaque identifier of the owning application or client process.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BackdropClientId(pub u64);

/// Opaque identifier of a host-verified trusted-WGSL backdrop shader program.
///
/// The compositor resolves this handle against its trusted compiler registry;
/// clients never supply raw GPU bytecode or unverified shader source.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TrustedBackdropShaderId(pub u64);

/// Resource and safety caps enforced by a host compositor for one client.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CompositorBackdropLimits {
    /// Maximum passes allowed inside a single scoped backdrop region (at most
    /// [`DEFAULT_MAX_BACKDROP_PASSES`]).
    pub max_passes_per_region: u8,
    /// Maximum cumulative sampling margin across a region's passes, in physical
    /// pixels.
    pub max_sampling_margin_px: u16,
    /// Maximum uniform block byte length for each pass (at most
    /// [`DEFAULT_MAX_BACKDROP_UNIFORM_BYTES`]).
    pub max_uniform_bytes: u16,
    /// Maximum number of scoped backdrop regions a single window may declare.
    pub max_regions_per_window: u16,
    /// Maximum sum of expanded capture footprints across a window's backdrop
    /// regions, in physical pixels.
    pub max_cumulative_footprint_pixels: u64,
    /// Maximum total VRAM scratch budget charged to one client, in bytes.
    pub max_scratch_bytes: u64,
    /// Alignment quantum for size-classed VRAM scratch targets, in pixels.
    pub scratch_size_class_px: u32,
}

impl Default for CompositorBackdropLimits {
    fn default() -> Self {
        Self {
            max_passes_per_region: 4,
            max_sampling_margin_px: DEFAULT_MAX_BACKDROP_SAMPLING_MARGIN_PX,
            max_uniform_bytes: 256,
            max_regions_per_window: DEFAULT_MAX_BACKDROP_REGIONS_PER_WINDOW,
            max_cumulative_footprint_pixels: DEFAULT_MAX_BACKDROP_CUMULATIVE_FOOTPRINT_PIXELS,
            max_scratch_bytes: DEFAULT_MAX_BACKDROP_SCRATCH_BYTES,
            scratch_size_class_px: DEFAULT_BACKDROP_SCRATCH_SIZE_CLASS_PX,
        }
    }
}

/// Per-application capability grant controlling access to host compositor
/// backdrop sampling.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackdropCapability {
    /// Backdrop sampling is disabled; compositor forces direct scanout bypass
    /// and rejects or ignores backdrop region requests.
    Denied,
    /// Backdrop sampling is permitted within the given bounded resource limits.
    Granted(CompositorBackdropLimits),
}

/// Errors returned when validating or converting compositor backdrop metadata.
#[derive(Clone, Debug, PartialEq, Error)]
pub enum BackdropContractError {
    /// Metadata contract version does not match [`COMPOSITOR_BACKDROP_CONTRACT_VERSION`].
    #[error("unsupported compositor backdrop contract version {found} (expected {expected})")]
    UnsupportedVersion {
        /// Version supplied by the caller.
        found: u32,
        /// Version required by this compositor.
        expected: u32,
    },
    /// Client requested backdrop regions without a granted capability.
    #[error("backdrop sampling capability denied for client")]
    CapabilityDenied,
    /// Window declared more backdrop regions than its capability allows.
    #[error("window declared {count} backdrop regions (limit {max})")]
    TooManyRegions {
        /// Number of declared regions.
        count: usize,
        /// Maximum allowed regions.
        max: u16,
    },
    /// A scoped backdrop region contained zero shader passes.
    #[error("backdrop region {region_index} declared zero shader passes")]
    EmptyPassList {
        /// Index of the offending region.
        region_index: usize,
    },
    /// A scoped backdrop region exceeded the per-region pass limit.
    #[error("backdrop region {region_index} declared {count} passes (limit {max})")]
    TooManyPasses {
        /// Index of the offending region.
        region_index: usize,
        /// Number of passes declared.
        count: usize,
        /// Maximum allowed passes.
        max: u8,
    },
    /// A pass uniform block exceeded the allowed byte cap.
    #[error(
        "backdrop region {region_index} pass {pass_index} uniforms take {bytes} bytes (limit {max})"
    )]
    UniformBlockTooLarge {
        /// Index of the offending region.
        region_index: usize,
        /// Index of the offending pass inside the region.
        pass_index: usize,
        /// Provided uniform payload size in bytes.
        bytes: usize,
        /// Maximum allowed uniform payload size in bytes.
        max: u16,
    },
    /// Cumulative sampling margin across a region's passes exceeded the cap.
    #[error(
        "backdrop region {region_index} cumulative sampling margin {margin_px} px exceeds limit {max_px} px"
    )]
    SamplingMarginExceeded {
        /// Index of the offending region.
        region_index: usize,
        /// Cumulative sampling margin in physical pixels.
        margin_px: u32,
        /// Maximum allowed sampling margin in physical pixels.
        max_px: u16,
    },
    /// Region bounds or corner radii were non-finite, negative, or empty.
    #[error("backdrop region {region_index} has invalid bounds or corner radii")]
    InvalidBounds {
        /// Index of the offending region.
        region_index: usize,
    },
    /// Region composite alpha was non-finite or outside `[0.0, 1.0]`.
    #[error("backdrop region {region_index} alpha {alpha} is outside [0.0, 1.0]")]
    InvalidAlpha {
        /// Index of the offending region.
        region_index: usize,
        /// Invalid alpha value.
        alpha: f32,
    },
    /// Cumulative capture footprint across all regions in a window exceeded the cap.
    #[error("window cumulative backdrop footprint {pixels} px exceeds limit {max_pixels} px")]
    CumulativeFootprintExceeded {
        /// Cumulative expanded capture pixel count.
        pixels: u64,
        /// Maximum allowed pixel footprint.
        max_pixels: u64,
    },
    /// Client VRAM scratch usage exceeded the configured budget.
    #[error("client backdrop scratch reservation {bytes} B exceeds limit {max_bytes} B")]
    ScratchBudgetExceeded {
        /// Requested scratch bytes.
        bytes: u64,
        /// Maximum allowed scratch bytes.
        max_bytes: u64,
    },
    /// A `RenderEffect` node cannot be lowered into a trusted backdrop shader pass.
    #[error("render effect contains a non-shader pass or unresolved shader handle")]
    UnsupportedEffectPass,
}

/// One bounded, effect-agnostic trusted-WGSL shader pass in a backdrop chain.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackdropShaderPass {
    shader: TrustedBackdropShaderId,
    sampling_margin_px: u16,
    uniforms: ArrayVec<u8, DEFAULT_MAX_BACKDROP_UNIFORM_BYTES>,
}

impl BackdropShaderPass {
    /// Builds a shader pass with an opaque trusted shader handle, per-pass
    /// sampling margin in physical pixels, and uniform payload (`<= 256` bytes).
    pub fn new(
        shader: TrustedBackdropShaderId,
        sampling_margin_px: u16,
        uniform_bytes: &[u8],
    ) -> Result<Self, BackdropContractError> {
        if uniform_bytes.len() > DEFAULT_MAX_BACKDROP_UNIFORM_BYTES {
            return Err(BackdropContractError::UniformBlockTooLarge {
                region_index: 0,
                pass_index: 0,
                bytes: uniform_bytes.len(),
                max: u16::try_from(DEFAULT_MAX_BACKDROP_UNIFORM_BYTES)
                    .expect("default uniform cap fits u16"),
            });
        }
        let mut uniforms = ArrayVec::new();
        uniforms.extend(uniform_bytes.iter().copied());
        Ok(Self {
            shader,
            sampling_margin_px,
            uniforms,
        })
    }

    /// Returns the opaque handle of the trusted shader program for this pass.
    pub const fn shader(&self) -> TrustedBackdropShaderId {
        self.shader
    }

    /// Returns the outward sampling margin this pass reads around its destination
    /// pixels, in physical pixels.
    pub const fn sampling_margin_px(&self) -> u16 {
        self.sampling_margin_px
    }

    /// Returns the packed uniform payload bytes for this pass.
    pub fn uniform_bytes(&self) -> &[u8] {
        self.uniforms.as_slice()
    }
}

/// One window-local backdrop sampling region with an ordered chain of trusted
/// shader passes.
#[derive(Clone, Debug, PartialEq)]
pub struct ScopedBackdropRegion {
    /// Region rectangle in window-local physical pixels.
    pub bounds: Rect,
    /// Rounded corner radii clipping the composited backdrop output, in physical
    /// pixels.
    pub corner_radii: CornerRadii,
    /// Final composite opacity in `[0.0, 1.0]`.
    pub alpha: f32,
    /// Ordered shader passes evaluated over the captured backdrop (1..=4).
    pub passes: ArrayVec<BackdropShaderPass, DEFAULT_MAX_BACKDROP_PASSES>,
}

impl ScopedBackdropRegion {
    /// Creates a scoped backdrop region from validated passes.
    pub fn new(
        bounds: Rect,
        corner_radii: CornerRadii,
        alpha: f32,
        passes: impl IntoIterator<Item = BackdropShaderPass>,
    ) -> Result<Self, BackdropContractError> {
        let mut collected = ArrayVec::new();
        for pass in passes {
            if collected.try_push(pass).is_err() {
                return Err(BackdropContractError::TooManyPasses {
                    region_index: 0,
                    count: DEFAULT_MAX_BACKDROP_PASSES + 1,
                    max: u8::try_from(DEFAULT_MAX_BACKDROP_PASSES)
                        .expect("default pass cap fits u8"),
                });
            }
        }
        if collected.is_empty() {
            return Err(BackdropContractError::EmptyPassList { region_index: 0 });
        }
        Ok(Self {
            bounds,
            corner_radii,
            alpha,
            passes: collected,
        })
    }

    /// Lowers a Cranpose [`RenderEffect`] shader chain into an effect-agnostic
    /// [`ScopedBackdropRegion`].
    ///
    /// Each [`RuntimeShader`] in the chain is resolved to a host-registered
    /// [`TrustedBackdropShaderId`] by `resolve_shader`. Non-shader effects
    /// (such as unlowered blur/offset primitives) or shaders whose active
    /// uniform prefix exceeds `256` bytes return an error.
    pub fn from_render_effect(
        bounds: Rect,
        corner_radii: CornerRadii,
        alpha: f32,
        effect: &RenderEffect,
        scale: f32,
        mut resolve_shader: impl FnMut(&RuntimeShader) -> Option<TrustedBackdropShaderId>,
    ) -> Result<Self, BackdropContractError> {
        let safe_scale = if is_finite_positive(scale) {
            scale
        } else {
            1.0
        };
        let mut shaders: Vec<&RuntimeShader> = Vec::new();
        collect_shader_chain(effect, &mut shaders)?;
        if shaders.len() > DEFAULT_MAX_BACKDROP_PASSES {
            return Err(BackdropContractError::TooManyPasses {
                region_index: 0,
                count: shaders.len(),
                max: u8::try_from(DEFAULT_MAX_BACKDROP_PASSES).expect("default pass cap fits u8"),
            });
        }
        let mut passes: ArrayVec<BackdropShaderPass, DEFAULT_MAX_BACKDROP_PASSES> = ArrayVec::new();
        for (pass_index, shader) in shaders.into_iter().enumerate() {
            let handle =
                resolve_shader(shader).ok_or(BackdropContractError::UnsupportedEffectPass)?;
            let margin_px =
                ceil_nonnegative_u16(shader.input_padding() * safe_scale).ok_or_else(|| {
                    BackdropContractError::SamplingMarginExceeded {
                        region_index: 0,
                        margin_px: u32::from(u16::MAX),
                        max_px: DEFAULT_MAX_BACKDROP_SAMPLING_MARGIN_PX,
                    }
                })?;
            let raw_bytes = bytemuck::cast_slice::<f32, u8>(shader.uniforms());
            if raw_bytes.len() > DEFAULT_MAX_BACKDROP_UNIFORM_BYTES {
                return Err(BackdropContractError::UniformBlockTooLarge {
                    region_index: 0,
                    pass_index,
                    bytes: raw_bytes.len(),
                    max: u16::try_from(DEFAULT_MAX_BACKDROP_UNIFORM_BYTES)
                        .expect("default uniform cap fits u16"),
                });
            }
            let pass = BackdropShaderPass::new(handle, margin_px, raw_bytes)?;
            passes.push(pass);
        }
        Self::new(bounds, corner_radii, alpha, passes)
    }

    /// Returns the sum of per-pass sampling margins across this region's chain,
    /// in physical pixels.
    pub fn cumulative_sampling_margin_px(&self) -> u32 {
        self.passes.iter().fold(0_u32, |acc, pass| {
            acc.saturating_add(u32::from(pass.sampling_margin_px))
        })
    }

    /// Returns the compositor-space capture rectangle for this region placed at
    /// `surface_origin`, expanded by its cumulative sampling margin.
    pub fn expanded_capture_rect(&self, surface_origin: Point) -> Rect {
        let margin = self.cumulative_sampling_margin_px() as f32;
        let placed = self.bounds.translate(surface_origin.x, surface_origin.y);
        Rect {
            x: placed.x - margin,
            y: placed.y - margin,
            width: placed.width + margin * 2.0,
            height: placed.height + margin * 2.0,
        }
    }

    /// Returns the expanded capture footprint of this region in whole physical
    /// pixels.
    pub fn footprint_pixels(&self) -> u64 {
        let capture = self.expanded_capture_rect(Point::ZERO);
        let width = ceil_nonnegative_u64(capture.width);
        let height = ceil_nonnegative_u64(capture.height);
        width.saturating_mul(height)
    }
}

/// Per-window backdrop metadata published by a client to its host compositor.
#[derive(Clone, Debug, PartialEq)]
pub struct WindowBackdropMetadata {
    /// Contract version; must equal [`COMPOSITOR_BACKDROP_CONTRACT_VERSION`].
    pub version: u32,
    /// Scoped backdrop regions declared by the window in paint order.
    pub regions: Vec<ScopedBackdropRegion>,
}

impl Default for WindowBackdropMetadata {
    fn default() -> Self {
        Self::empty()
    }
}

impl WindowBackdropMetadata {
    /// Creates empty backdrop metadata eligible for unconditional zero-cost
    /// direct scanout bypass.
    pub const fn empty() -> Self {
        Self {
            version: COMPOSITOR_BACKDROP_CONTRACT_VERSION,
            regions: Vec::new(),
        }
    }

    /// Creates versioned backdrop metadata with the given regions.
    pub const fn new(regions: Vec<ScopedBackdropRegion>) -> Self {
        Self {
            version: COMPOSITOR_BACKDROP_CONTRACT_VERSION,
            regions,
        }
    }

    /// Returns `true` when the window declares no backdrop regions and can
    /// bypass backdrop compositing at zero cost.
    pub fn direct_scanout_eligible(&self) -> bool {
        self.regions.is_empty()
    }

    /// Validates this metadata against a client's [`BackdropCapability`].
    ///
    /// Empty metadata always validates cleanly as a direct-scanout bypass, even
    /// when `capability` is [`BackdropCapability::Denied`].
    pub fn validate(
        &self,
        capability: BackdropCapability,
    ) -> Result<ValidatedWindowBackdrops, BackdropContractError> {
        if self.version != COMPOSITOR_BACKDROP_CONTRACT_VERSION {
            return Err(BackdropContractError::UnsupportedVersion {
                found: self.version,
                expected: COMPOSITOR_BACKDROP_CONTRACT_VERSION,
            });
        }
        if self.regions.is_empty() {
            return Ok(ValidatedWindowBackdrops {
                direct_scanout_bypass: true,
                cumulative_footprint_pixels: 0,
                max_sampling_margin_px: 0,
            });
        }
        let limits = match capability {
            BackdropCapability::Denied => return Err(BackdropContractError::CapabilityDenied),
            BackdropCapability::Granted(limits) => limits,
        };
        validate_regions(&self.regions, limits)
    }
}

/// Summary produced by [`WindowBackdropMetadata::validate`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ValidatedWindowBackdrops {
    /// Whether the window bypasses backdrop compositing at zero cost.
    pub direct_scanout_bypass: bool,
    /// Sum of expanded capture footprints across all declared regions, in pixels.
    pub cumulative_footprint_pixels: u64,
    /// Largest cumulative sampling margin among declared regions, in pixels.
    pub max_sampling_margin_px: u16,
}

fn validate_regions(
    regions: &[ScopedBackdropRegion],
    limits: CompositorBackdropLimits,
) -> Result<ValidatedWindowBackdrops, BackdropContractError> {
    if regions.len() > usize::from(limits.max_regions_per_window) {
        return Err(BackdropContractError::TooManyRegions {
            count: regions.len(),
            max: limits.max_regions_per_window,
        });
    }
    let effective_max_passes =
        usize::from(limits.max_passes_per_region).min(DEFAULT_MAX_BACKDROP_PASSES);
    let effective_max_uniforms =
        usize::from(limits.max_uniform_bytes).min(DEFAULT_MAX_BACKDROP_UNIFORM_BYTES);
    let mut total_pixels: u64 = 0;
    let mut max_margin: u16 = 0;

    for (region_index, region) in regions.iter().enumerate() {
        validate_region_geometry(region, region_index)?;
        if region.passes.is_empty() {
            return Err(BackdropContractError::EmptyPassList { region_index });
        }
        if region.passes.len() > effective_max_passes {
            return Err(BackdropContractError::TooManyPasses {
                region_index,
                count: region.passes.len(),
                max: u8::try_from(effective_max_passes).expect("effective pass cap fits u8"),
            });
        }
        for (pass_index, pass) in region.passes.iter().enumerate() {
            if pass.uniform_bytes().len() > effective_max_uniforms {
                return Err(BackdropContractError::UniformBlockTooLarge {
                    region_index,
                    pass_index,
                    bytes: pass.uniform_bytes().len(),
                    max: u16::try_from(effective_max_uniforms)
                        .expect("effective uniform cap fits u16"),
                });
            }
        }
        let margin = region.cumulative_sampling_margin_px();
        if margin > u32::from(limits.max_sampling_margin_px) {
            return Err(BackdropContractError::SamplingMarginExceeded {
                region_index,
                margin_px: margin,
                max_px: limits.max_sampling_margin_px,
            });
        }
        let margin_u16 = u16::try_from(margin).expect("validated margin fits u16");
        max_margin = max_margin.max(margin_u16);
        total_pixels = total_pixels.saturating_add(region.footprint_pixels());
        if total_pixels > limits.max_cumulative_footprint_pixels {
            return Err(BackdropContractError::CumulativeFootprintExceeded {
                pixels: total_pixels,
                max_pixels: limits.max_cumulative_footprint_pixels,
            });
        }
    }

    Ok(ValidatedWindowBackdrops {
        direct_scanout_bypass: false,
        cumulative_footprint_pixels: total_pixels,
        max_sampling_margin_px: max_margin,
    })
}

fn validate_region_geometry(
    region: &ScopedBackdropRegion,
    region_index: usize,
) -> Result<(), BackdropContractError> {
    let b = region.bounds;
    let radii = [
        region.corner_radii.top_left,
        region.corner_radii.top_right,
        region.corner_radii.bottom_right,
        region.corner_radii.bottom_left,
    ];
    let bounds_ok = b.x.is_finite()
        && b.y.is_finite()
        && b.width.is_finite()
        && b.height.is_finite()
        && b.width > 0.0
        && b.height > 0.0;
    let radii_ok = radii.iter().all(|r| r.is_finite() && *r >= 0.0);
    if !bounds_ok || !radii_ok {
        return Err(BackdropContractError::InvalidBounds { region_index });
    }
    if !region.alpha.is_finite() || !(0.0..=1.0).contains(&region.alpha) {
        return Err(BackdropContractError::InvalidAlpha {
            region_index,
            alpha: region.alpha,
        });
    }
    Ok(())
}

fn collect_shader_chain<'a>(
    effect: &'a RenderEffect,
    out: &mut Vec<&'a RuntimeShader>,
) -> Result<(), BackdropContractError> {
    match effect {
        RenderEffect::Shader { shader } => {
            out.push(shader.as_ref());
            Ok(())
        }
        RenderEffect::Chain { first, second } => {
            collect_shader_chain(first, out)?;
            collect_shader_chain(second, out)
        }
        RenderEffect::Blur { .. } | RenderEffect::Offset { .. } => {
            Err(BackdropContractError::UnsupportedEffectPass)
        }
    }
}

fn ceil_nonnegative_u16(value: f32) -> Option<u16> {
    if !value.is_finite() || value < 0.0 {
        return None;
    }
    let ceiled = value.ceil();
    if ceiled > f32::from(u16::MAX) {
        return None;
    }
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "value is finite, non-negative, ceiled, and <= u16::MAX"
    )]
    Some(ceiled as u16)
}

fn ceil_nonnegative_u64(value: f32) -> u64 {
    if !is_finite_positive(value) {
        return 0;
    }
    let ceiled = value.ceil().min(1_000_000_000.0);
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "value is finite, positive, ceiled, and capped well below u64::MAX"
    )]
    {
        ceiled as u64
    }
}
