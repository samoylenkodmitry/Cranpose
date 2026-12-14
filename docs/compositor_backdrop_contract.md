# Host Compositor Scoped Backdrop Region Contract

This document defines the effect-agnostic, trusted-WGSL scoped backdrop region
metadata contract shared between Cranpose clients and host OS compositors
(including CranOS).

## Design Principles

1. **Effect-agnostic**: The host compositor never embeds hardcoded glass, blur,
   or material shader code. Every backdrop pass references an opaque
   `TrustedBackdropShaderId` minted by the host's trusted shader compiler plus a
   bounded uniform payload.
2. **Unconditional zero-cost bypass**: A surface with empty
   `WindowBackdropMetadata` (or zero visible clipped backdrop regions) stays in
   `SurfaceScanoutMode::DirectScanoutBypass`, schedules zero passes, and
   reserves zero VRAM scratch bytes.
3. **Unconditional exclusion of protected surfaces**: Any surface marked
   `protected` (DRM playback, password entry, secure overlays) is excluded from
   every upper surface's backdrop capture. Any intersection between a lower
   protected surface and an upper region's margin-expanded `capture_rect` is
   recorded in `PlannedBackdropPass::protected_exclusions` and overwritten under
   `ProtectedBackdropPolicy::SubstituteColor` before the shader runs.
4. **Per-client capability grants and bounded resources**: Clients hold either
   `BackdropCapability::Denied` or `BackdropCapability::Granted(limits)`. All
   limits are validated atomically before committing VRAM scratch reservations.

## Default Limits (`CompositorBackdropLimits`)

| Resource | Default cap | Constant |
| --- | --- | --- |
| Contract version | `1` | `COMPOSITOR_BACKDROP_CONTRACT_VERSION` |
| Passes per region | `4` | `DEFAULT_MAX_BACKDROP_PASSES` |
| Cumulative sampling margin | `64 px` | `DEFAULT_MAX_BACKDROP_SAMPLING_MARGIN_PX` |
| Per-pass uniform block | `256 B` | `DEFAULT_MAX_BACKDROP_UNIFORM_BYTES` |
| Regions per window | `16` | `DEFAULT_MAX_BACKDROP_REGIONS_PER_WINDOW` |
| Cumulative capture footprint | `8,294,400 px` (4 x 1080p) | `DEFAULT_MAX_BACKDROP_CUMULATIVE_FOOTPRINT_PIXELS` |
| Per-client VRAM scratch | `64 MiB` | `DEFAULT_MAX_BACKDROP_SCRATCH_BYTES` |
| Scratch size-class quantum | `64 px` | `DEFAULT_BACKDROP_SCRATCH_SIZE_CLASS_PX` |

## Trusted-WGSL Static Verification

Host compilers validate every registered backdrop shader through
`cranpose_shader_passes::validate_trusted_backdrop_module` (zero WGSL parser
dependency) or `cranpose_shader_precompile::validate_trusted_backdrop_wgsl`
(which parses WGSL and validates IR with `naga::valid::Capabilities::empty()`):

- **Stages**: exactly one `@fragment` entry point and an optional `@vertex`
  entry point; `@compute`, `@task`, and `@mesh` stages are rejected.
- **Bindings**: at most one `var<uniform>` buffer (`<= 256 B`), bounded
  non-multisampled `texture_2d<f32>` bindings (default `<= 1`), and bounded
  non-comparison `sampler` bindings (default `<= 1`).
- **Forbidden constructs**: `var<storage>`, `texture_storage_*`,
  `textureStore`, `atomic<T>`, atomic instructions, `var<workgroup>`, control
  and memory barriers, immediate/push-constant buffers, binding arrays, ray
  queries, and acceleration structures.

## Stacking, Upward Damage Propagation, and Scratch Reclaim

`plan_compositor_backdrops` evaluates surfaces strictly bottom-to-top:

1. Lower-layer damage rects are clipped to `display_bounds`.
2. For each active backdrop region, `capture_rect` expands window-local bounds
   by `cumulative_sampling_margin_px()` and clips to `display_bounds`.
3. If any active damage intersects `capture_rect`, that pass is marked `dirty`
   and its `region_bounds` is appended to active damage so stacked translucent
   surfaces above it inherit the invalidation.
4. Scratch targets are rounded up to multiples of `scratch_size_class_px`
   (`BackdropScratchClass::for_rect`) and charged per `BackdropClientId` in
   `BackdropScratchLedger`. On client exit or crash, `reclaim_client` releases
   100% of that client's reserved scratch bytes.

## Crate Entry Points

- `cranpose_ui_graphics::compositor_backdrop`: metadata types, `RenderEffect`
  lowering (`ScopedBackdropRegion::from_render_effect`), validation, scratch
  ledger, and `plan_compositor_backdrops`.
- `cranpose_shader_passes::validate_trusted_backdrop_module`: parser-free
  `naga::Module` policy verifier.
- `cranpose_shader_precompile::validate_trusted_backdrop_wgsl`: WGSL source
  entry point for host/build-time compilers.
