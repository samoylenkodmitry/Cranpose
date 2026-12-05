// Front-to-back opaque interior depth pre-pass, half-resolution soft-shadow
// mask pass, and direct full-resolution translucent tail for soft-shadowed 3D
// scenes, letting tile GPUs use early-Z rejection and skipping the mask pass
// when no opaque surface contributes to it.

use cranpose_ui_graphics::space::Multisample;

use super::{
    PreparedSurface, ScenePhase, StepPipeline, draw_surfaces, encode_scene_step,
    portals::PreparedWindows,
};
use crate::{
    collect::SceneDraw,
    frame_graph::FrameCommandRecorder,
    render::GpuRenderer,
    scene_pass::{
        ScenePage, ScenePipeline, ShadedVariant, ShadowMap, SoftShadowMode, soft_mask_shift,
    },
};

// Half-resolution shadow mask dimensions and optional shifted `ScenePage` so
// the mask's 2x2 grid stays aligned with scene-local pixels across scroll.
pub(super) fn soft_mask_layout(
    scene: &SceneDraw,
    page: ScenePage,
    samples: Multisample,
    mode: ShadowMode,
) -> ((u32, u32), Option<ScenePage>) {
    let mask_size = if samples == Multisample::Off {
        ((page.size.0 + 2).div_ceil(2), (page.size.1 + 2).div_ceil(2))
    } else {
        (page.size.0.div_ceil(2), page.size.1.div_ceil(2))
    };
    let shift = soft_mask_shift(scene, page);
    let mask_page = (mode == ShadowMode::Soft)
        .then_some(ScenePage {
            scale: page.scale,
            offset: [page.offset[0] + shift[0], page.offset[1] + shift[1]],
            size: (mask_size.0 * 2, mask_size.1 * 2),
        })
        .filter(|&mp| mp != page);
    (mask_size, mask_page)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ShadowMode {
    Hard,
    Soft,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ResolvedShadow {
    Hard,
    SoftDirect,
    SoftMasked { mask_size: (u32, u32) },
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum HostDepth {
    None,
    Present,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum StepShadow {
    None,
    Hard,
    SoftDirect {
        host_depth: HostDepth,
    },
    SoftMasked {
        host_depth: HostDepth,
        mask_size: (u32, u32),
    },
}

impl StepShadow {
    pub(super) fn uses_prepass(self) -> bool {
        matches!(self, Self::SoftDirect { .. } | Self::SoftMasked { .. })
    }

    pub(super) fn mask_size(self) -> Option<(u32, u32)> {
        match self {
            Self::SoftMasked { mask_size, .. } => Some(mask_size),
            Self::None | Self::Hard | Self::SoftDirect { .. } => None,
        }
    }

    pub(super) fn host_depth(self) -> HostDepth {
        match self {
            Self::SoftDirect { host_depth } | Self::SoftMasked { host_depth, .. } => host_depth,
            Self::None | Self::Hard => HostDepth::None,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum SoftSurfacePlan<'r> {
    None,
    Opaque {
        pipeline: &'r wgpu::RenderPipeline,
        shaded: bool,
    },
    Translucent {
        pipeline: &'r wgpu::RenderPipeline,
        shaded: bool,
    },
}

impl SoftSurfacePlan<'_> {
    pub(super) fn writes_opaque_depth(self) -> bool {
        matches!(self, Self::Opaque { .. })
    }

    pub(super) fn is_translucent(self) -> bool {
        matches!(self, Self::Translucent { .. })
    }
}

// Resolves each soft-shadowed surface's pipeline (own shader or lit stand-in)
// once per frame before classifying its depth pass, reusing the shader index
// noted during `prepare_surface` so no extra shader-cache searches run.
pub(super) fn plan_soft_surfaces<'r>(
    renderer: &'r GpuRenderer,
    draws: &[PreparedSurface<'_>],
    samples: Multisample,
    mode: SoftShadowMode,
) -> Vec<SoftSurfacePlan<'r>> {
    let lit_masked = (mode == SoftShadowMode::Masked)
        .then(|| renderer.scene_surface_pipeline(ScenePipeline::ShadowedSoftMasked, samples))
        .flatten();
    let mut lit_direct: Option<Option<&'r wgpu::RenderPipeline>> = None;
    draws
        .iter()
        .map(|draw| {
            plan_one_soft_surface(renderer, draw, samples, mode, (lit_masked, &mut lit_direct))
        })
        .collect()
}

fn resolve_lit_direct<'r>(
    renderer: &'r GpuRenderer,
    samples: Multisample,
    cache: &mut Option<Option<&'r wgpu::RenderPipeline>>,
) -> Option<&'r wgpu::RenderPipeline> {
    *cache.get_or_insert_with(|| {
        renderer.scene_surface_pipeline(ScenePipeline::ShadowedSoft, samples)
    })
}

fn plan_one_soft_surface<'r>(
    renderer: &'r GpuRenderer,
    draw: &PreparedSurface<'_>,
    samples: Multisample,
    mode: SoftShadowMode,
    (lit_masked, lit_direct): (
        Option<&'r wgpu::RenderPipeline>,
        &mut Option<Option<&'r wgpu::RenderPipeline>>,
    ),
) -> SoftSurfacePlan<'r> {
    let surface_mode = if mode == SoftShadowMode::Masked && draw.held.alpha >= 1.0 {
        SoftShadowMode::Masked
    } else {
        SoftShadowMode::Direct
    };
    match draw.phase {
        ScenePhase::Opaque => match surface_mode {
            SoftShadowMode::Masked => {
                lit_masked.map_or(SoftSurfacePlan::None, |pipeline| SoftSurfacePlan::Opaque {
                    pipeline,
                    shaded: false,
                })
            }
            SoftShadowMode::Direct => resolve_lit_direct(renderer, samples, lit_direct).map_or(
                SoftSurfacePlan::None,
                |pipeline| SoftSurfacePlan::Translucent {
                    pipeline,
                    shaded: false,
                },
            ),
        },
        ScenePhase::Shaded => {
            let Some(shaded_index) = draw.shaded_index else {
                return SoftSurfacePlan::None;
            };
            let own = draw.shaded.as_ref().and_then(|_| {
                renderer.scene_shaded_soft_pipeline(shaded_index, samples, surface_mode)
            });
            if let Some((pipeline, resolved)) = own {
                return match resolved {
                    SoftShadowMode::Masked => SoftSurfacePlan::Opaque {
                        pipeline,
                        shaded: true,
                    },
                    SoftShadowMode::Direct => SoftSurfacePlan::Translucent {
                        pipeline,
                        shaded: true,
                    },
                };
            }
            let known_translucent = surface_mode == SoftShadowMode::Direct
                || renderer
                    .scene_pass
                    .shaded_at(shaded_index)
                    .is_some_and(|kept| kept.alpha_preserved() == Some(false));
            if known_translucent {
                resolve_lit_direct(renderer, samples, lit_direct).map_or(
                    SoftSurfacePlan::None,
                    |pipeline| SoftSurfacePlan::Translucent {
                        pipeline,
                        shaded: false,
                    },
                )
            } else {
                lit_masked.map_or(SoftSurfacePlan::None, |pipeline| SoftSurfacePlan::Opaque {
                    pipeline,
                    shaded: false,
                })
            }
        }
        _ => SoftSurfacePlan::None,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SoftMaskRole {
    Skip,
    MaskEligible,
    DirectOnly,
}

fn soft_mask_role(
    renderer: &GpuRenderer,
    phase: ScenePhase,
    alpha: f32,
    shaded_index: Option<usize>,
) -> SoftMaskRole {
    if !matches!(phase, ScenePhase::Opaque | ScenePhase::Shaded) {
        return SoftMaskRole::Skip;
    }
    if alpha < 1.0 {
        return SoftMaskRole::DirectOnly;
    }
    match phase {
        ScenePhase::Opaque => SoftMaskRole::MaskEligible,
        ScenePhase::Shaded => {
            let lowers_alpha = shaded_index
                .and_then(|index| renderer.scene_pass.shaded_at(index))
                .is_some_and(|kept| kept.alpha_preserved() == Some(false));
            if lowers_alpha {
                SoftMaskRole::DirectOnly
            } else {
                SoftMaskRole::MaskEligible
            }
        }
        _ => SoftMaskRole::Skip,
    }
}

pub(super) fn writes_soft_mask(
    renderer: &GpuRenderer,
    phase: ScenePhase,
    alpha: f32,
    shaded_index: Option<usize>,
) -> bool {
    soft_mask_role(renderer, phase, alpha, shaded_index) == SoftMaskRole::MaskEligible
}

fn classify_soft_surface(renderer: &GpuRenderer, draw: &PreparedSurface<'_>) -> SoftMaskRole {
    soft_mask_role(renderer, draw.phase, draw.held.alpha, draw.shaded_index)
}

// Front-to-back iterator of surfaces whose opaque interior depth is written
// before soft-shadow shading.
pub(super) fn opaque_prepass_draws<'d>(
    draws: &'d [PreparedSurface<'d>],
    soft_plans: &[SoftSurfacePlan<'_>],
) -> impl Iterator<Item = &'d PreparedSurface<'d>> {
    draws
        .iter()
        .zip(soft_plans.iter().copied())
        .rev()
        .filter(|(_, plan)| plan.writes_opaque_depth())
        .map(|(draw, _)| draw)
}

pub(super) fn phase_draws<'d>(
    draws: &'d [PreparedSurface<'d>],
    soft_plans: &[SoftSurfacePlan<'_>],
    phase: ScenePhase,
    shadow: StepShadow,
) -> impl Iterator<Item = &'d PreparedSurface<'d>> {
    let soft_prepass = shadow.uses_prepass();
    draws.iter().enumerate().filter_map(move |(index, draw)| {
        let in_phase = draw.phase == phase
            && (!soft_prepass
                || !matches!(phase, ScenePhase::Opaque | ScenePhase::Shaded)
                || soft_plans
                    .get(index)
                    .is_some_and(|plan| plan.writes_opaque_depth()));
        in_phase.then_some(draw)
    })
}

pub(super) fn step_may_draw(
    draws: &[PreparedSurface<'_>],
    (kind, phase): (StepPipeline, ScenePhase),
    (shadow, windows): (StepShadow, Option<&PreparedWindows>),
) -> bool {
    let soft_prepass = shadow.uses_prepass();
    match kind {
        StepPipeline::OpaqueDepth | StepPipeline::TranslucentSoft => {
            soft_prepass
                && draws
                    .iter()
                    .any(|draw| matches!(draw.phase, ScenePhase::Opaque | ScenePhase::Shaded))
        }
        StepPipeline::Portals(_) => windows.is_some(),
        _ => draws.iter().any(|draw| draw.phase == phase),
    }
}

pub(super) fn step_is_empty(
    draws: &[PreparedSurface<'_>],
    soft_plans: &[SoftSurfacePlan<'_>],
    (kind, phase): (StepPipeline, ScenePhase),
    (shadow, windows): (StepShadow, Option<&PreparedWindows>),
) -> bool {
    let soft_prepass = shadow.uses_prepass();
    match kind {
        StepPipeline::OpaqueDepth => {
            !soft_prepass || !soft_plans.iter().any(|plan| plan.writes_opaque_depth())
        }
        StepPipeline::TranslucentSoft => {
            !soft_prepass || !soft_plans.iter().any(|plan| plan.is_translucent())
        }
        StepPipeline::Portals(_) => windows.is_none(),
        _ => phase_draws(draws, soft_plans, phase, shadow)
            .next()
            .is_none(),
    }
}

pub(super) fn draw_opaque_prepass<'d>(
    render_pass: &mut wgpu::RenderPass<'_>,
    (renderer, samples): (&GpuRenderer, Multisample),
    (draws, soft_plans): (&'d [PreparedSurface<'d>], &[SoftSurfacePlan<'_>]),
    (device, backdrop): (&wgpu::Device, Option<&wgpu::BindGroup>),
) {
    let Some(pipeline) = renderer.scene_surface_pipeline(ScenePipeline::OpaqueDepth, samples)
    else {
        return;
    };
    render_pass.set_pipeline(pipeline);
    draw_surfaces(
        render_pass,
        (
            renderer,
            StepPipeline::Fixed(ScenePipeline::OpaqueDepth),
            samples,
        ),
        opaque_prepass_draws(draws, soft_plans),
        (device, backdrop),
    );
}

fn draw_planned_surface(
    render_pass: &mut wgpu::RenderPass<'_>,
    draw: &PreparedSurface<'_>,
    (pipeline, shaded): (&wgpu::RenderPipeline, bool),
    (device, effects, backdrop): (
        &wgpu::Device,
        &crate::effect_renderer::EffectRenderer,
        Option<&wgpu::BindGroup>,
    ),
) {
    render_pass.set_pipeline(pipeline);
    let (x, y, width, height) = draw.scissor;
    render_pass.set_scissor_rect(x, y, width, height);
    draw.bind(render_pass, (device, effects), backdrop);
    if shaded {
        draw.bind_shaded(render_pass);
    }
    render_pass.draw_indexed(0..draw.buffers.index_count, 0, 0..1);
}

pub(super) fn draw_opaque_shaded_soft(
    render_pass: &mut wgpu::RenderPass<'_>,
    renderer: &GpuRenderer,
    (draws, soft_plans): (&[PreparedSurface<'_>], &[SoftSurfacePlan<'_>]),
    (device, backdrop): (&wgpu::Device, Option<&wgpu::BindGroup>),
) {
    let effects = &renderer.effect_renderer;
    for (draw, plan) in draws.iter().zip(soft_plans.iter().copied()) {
        if draw.phase != ScenePhase::Shaded {
            continue;
        }
        let SoftSurfacePlan::Opaque { pipeline, shaded } = plan else {
            continue;
        };
        draw_planned_surface(
            render_pass,
            draw,
            (pipeline, shaded),
            (device, effects, backdrop),
        );
    }
}

pub(super) fn shadow_steps(
    shadow_kind: Option<ResolvedShadow>,
    host_depth: HostDepth,
) -> (StepShadow, StepPipeline, (StepPipeline, ScenePhase)) {
    let step_shadow = match shadow_kind {
        None => StepShadow::None,
        Some(ResolvedShadow::Hard) => StepShadow::Hard,
        Some(ResolvedShadow::SoftDirect) => StepShadow::SoftDirect { host_depth },
        Some(ResolvedShadow::SoftMasked { mask_size }) => StepShadow::SoftMasked {
            host_depth,
            mask_size,
        },
    };
    let opaque = StepPipeline::Fixed(match shadow_kind {
        Some(ResolvedShadow::SoftMasked { .. }) => ScenePipeline::ShadowedSoftMasked,
        Some(ResolvedShadow::SoftDirect) => ScenePipeline::ShadowedSoft,
        Some(ResolvedShadow::Hard) => ScenePipeline::Shadowed,
        None => ScenePipeline::Plain,
    });
    let shaded = (
        StepPipeline::Shaded(match shadow_kind {
            Some(ResolvedShadow::SoftMasked { .. }) => ShadedVariant::ShadowedSoftMasked,
            Some(ResolvedShadow::SoftDirect) => ShadedVariant::ShadowedSoft,
            Some(ResolvedShadow::Hard) => ShadedVariant::Shadowed,
            None => ShadedVariant::Plain,
        }),
        ScenePhase::Shaded,
    );
    (step_shadow, opaque, shaded)
}

pub(super) fn colour_pass_steps(
    opaque: StepPipeline,
    shaded: (StepPipeline, ScenePhase),
    portal_pass: super::portals::PortalPass,
) -> [(StepPipeline, ScenePhase); 8] {
    [
        (StepPipeline::OpaqueDepth, ScenePhase::Opaque),
        (opaque, ScenePhase::Opaque),
        shaded,
        (StepPipeline::TranslucentSoft, ScenePhase::Opaque),
        (
            StepPipeline::Volumes(crate::scene_pass::VolumeVariant::Color),
            ScenePhase::Volume,
        ),
        (StepPipeline::Portals(portal_pass), ScenePhase::Portal),
        (StepPipeline::Fixed(ScenePipeline::Glow), ScenePhase::Glow),
        super::SHADED_GLOW,
    ]
}

// Draws soft-shadowed surfaces excluded from `OpaqueDepth` (layer alpha < 1 or
// shaders that may lower alpha) in back-to-front order after opaque surfaces.
pub(super) fn draw_translucent_soft(
    render_pass: &mut wgpu::RenderPass<'_>,
    (renderer, samples, host_depth): (&GpuRenderer, Multisample, HostDepth),
    (draws, soft_plans): (&[PreparedSurface<'_>], &[SoftSurfacePlan<'_>]),
    (device, backdrop): (&wgpu::Device, Option<&wgpu::BindGroup>),
) {
    let effects = &renderer.effect_renderer;
    for (draw, plan) in draws.iter().zip(soft_plans.iter().copied()) {
        let SoftSurfacePlan::Translucent { pipeline, shaded } = plan else {
            continue;
        };
        draw_planned_surface(
            render_pass,
            draw,
            (pipeline, shaded),
            (device, effects, backdrop),
        );
    }
    if host_depth == HostDepth::Present
        && samples == Multisample::Off
        && let Some(depth_pipeline) = renderer.scene_surface_pipeline(ScenePipeline::Depth, samples)
    {
        render_pass.set_pipeline(depth_pipeline);
        for (draw, plan) in draws.iter().zip(soft_plans.iter().copied()) {
            if !plan.is_translucent() {
                continue;
            }
            let (x, y, width, height) = draw.scissor;
            render_pass.set_scissor_rect(x, y, width, height);
            draw.bind(render_pass, (device, effects), backdrop);
            render_pass.draw_indexed(0..draw.buffers.index_count, 0, 0..1);
        }
    }
}

fn set_half_scissor(
    pass: &mut wgpu::RenderPass<'_>,
    sc: (u32, u32, u32, u32),
    (hw, hh): (u32, u32),
) -> bool {
    if sc.2 == 0 || sc.3 == 0 {
        return false;
    }
    // Pad by one mask texel on left/top and two on right/bottom to cover both
    // any odd-origin half-texel shift and the 2x2 bilinear neighborhood at
    // every visible full-res edge pixel across scroll.
    let x = (sc.0 / 2).saturating_sub(1).min(hw.saturating_sub(1));
    let y = (sc.1 / 2).saturating_sub(1).min(hh.saturating_sub(1));
    let right = ((sc.0 + sc.2).div_ceil(2) + 2).min(hw);
    let bottom = ((sc.1 + sc.3).div_ceil(2) + 2).min(hh);
    let w = right.saturating_sub(x).min(hw.saturating_sub(x));
    let h = bottom.saturating_sub(y).min(hh.saturating_sub(y));
    if w == 0 || h == 0 {
        return false;
    }
    pass.set_scissor_rect(x, y, w, h);
    true
}

#[derive(Clone, Copy)]
struct SoftShadowDemand {
    lit_opaque: bool,
    direct: bool,
}

// Requests the shadow pipelines and optional half-resolution mask targets for
// a scene; returns `None` while any required pipeline is still compiling.
pub(super) fn prepare_shadow_resources(
    renderer: &mut GpuRenderer,
    draws: &[PreparedSurface<'_>],
    samples: Multisample,
    mode: ShadowMode,
    mask_size: (u32, u32),
) -> Option<ResolvedShadow> {
    let compiler_active = renderer.pipelines.compiler.is_active();
    let needs_lit_opaque =
        draws.iter().any(|draw| draw.phase == ScenePhase::Opaque) || compiler_active;
    if mode == ShadowMode::Hard {
        let shadowed = !needs_lit_opaque
            || renderer
                .scene_surface_pipeline(ScenePipeline::Shadowed, samples)
                .is_some();
        let map_ready = renderer.scene_pass.shadow_map(&renderer.device).is_some();
        return (shadowed && map_ready).then_some(ResolvedShadow::Hard);
    }

    let mut has_mask_writer = false;
    let mut has_direct = false;
    for draw in draws {
        match classify_soft_surface(renderer, draw) {
            SoftMaskRole::Skip => {}
            SoftMaskRole::MaskEligible => has_mask_writer = true,
            SoftMaskRole::DirectOnly => has_direct = true,
        }
        if has_mask_writer && has_direct {
            break;
        }
    }
    if !has_mask_writer {
        let needs_direct = has_direct || compiler_active;
        let direct_ready = !needs_direct
            || renderer
                .scene_surface_pipeline(ScenePipeline::ShadowedSoft, samples)
                .is_some();
        let map_ready = renderer.scene_pass.shadow_map(&renderer.device).is_some();
        return (direct_ready && map_ready).then_some(ResolvedShadow::SoftDirect);
    }

    let demand = SoftShadowDemand {
        lit_opaque: needs_lit_opaque,
        direct: has_direct,
    };
    prepare_masked_soft_shadow(renderer, samples, demand, mask_size)
}

fn prepare_masked_soft_shadow(
    renderer: &mut GpuRenderer,
    samples: Multisample,
    demand: SoftShadowDemand,
    mask_size: (u32, u32),
) -> Option<ResolvedShadow> {
    // Request every required masked soft-shadow pipeline without short-circuiting
    // so background compilation builds them in parallel on the first frame.
    let masked_ready = !demand.lit_opaque
        || renderer
            .scene_surface_pipeline(ScenePipeline::ShadowedSoftMasked, samples)
            .is_some();
    let direct_ready = !demand.direct
        || renderer
            .scene_surface_pipeline(ScenePipeline::ShadowedSoft, samples)
            .is_some();
    let depth_samples = renderer
        .scene_surface_pipeline(ScenePipeline::OpaqueDepth, samples)
        .is_some();
    let depth_off = renderer
        .scene_surface_pipeline(ScenePipeline::OpaqueDepth, Multisample::Off)
        .is_some();
    let mask_off = renderer
        .scene_surface_pipeline(ScenePipeline::SoftShadowMask, Multisample::Off)
        .is_some();
    if !(masked_ready && direct_ready && depth_samples && depth_off && mask_off) {
        return None;
    }
    renderer
        .scene_pass
        .ensure_half_shadow_mask(
            &renderer.device,
            renderer.pipelines.composition_format,
            mask_size,
        )
        .map(|_| ResolvedShadow::SoftMasked { mask_size })
}

// Encodes the half-resolution mask pass when opaque masked soft surfaces exist,
// and returns the (base, optional masked) group-2 shadow bind groups for the pass.
pub(super) fn prepare_pass_shadow_groups<'r, C: FrameCommandRecorder>(
    recorder: &mut C,
    renderer: &'r GpuRenderer,
    shadow: StepShadow,
    draws: &[PreparedSurface<'_>],
    soft_plans: &[SoftSurfacePlan<'_>],
) -> (&'r wgpu::BindGroup, Option<&'r wgpu::BindGroup>) {
    let mask_group = match (shadow.mask_size(), &renderer.scene_pass.shadow_map) {
        (Some(mask_size), Some(map))
            if soft_plans.iter().any(|plan| plan.writes_opaque_depth()) =>
        {
            encode_half_shadow_mask(recorder, renderer, map, mask_size, draws, soft_plans);
            map.half_mask(mask_size).map(|mask| &mask.scene_group)
        }
        _ => None,
    };
    let base_group = match (shadow, &renderer.scene_pass.shadow_map) {
        (
            StepShadow::Hard | StepShadow::SoftDirect { .. } | StepShadow::SoftMasked { .. },
            Some(map),
        ) => &map.group,
        _ => renderer.scene_no_shadow(),
    };
    (base_group, mask_group)
}

// Encodes scene steps for a pass with an active half-resolution soft-shadow
// mask, switching `@group(2)` only for steps that sample the mask.
pub(super) fn encode_masked_scene_steps(
    render_pass: &mut wgpu::RenderPass<'_>,
    (renderer, samples, shadow): (&GpuRenderer, Multisample, StepShadow),
    steps: &[(StepPipeline, ScenePhase)],
    (draws, soft_plans, windows, backdrop): (
        &[PreparedSurface<'_>],
        &[SoftSurfacePlan<'_>],
        Option<&PreparedWindows>,
        Option<&wgpu::BindGroup>,
    ),
    (base_shadow_group, mask_group): (&wgpu::BindGroup, &wgpu::BindGroup),
) -> u8 {
    let step_ctx = (shadow, windows);
    let mut drew = 0_u8;
    let mut bound_mask = false;
    for (index, &step) in steps.iter().enumerate() {
        if step_is_empty(draws, soft_plans, step, step_ctx) {
            continue;
        }
        let want_mask = matches!(
            step.0,
            StepPipeline::Fixed(ScenePipeline::ShadowedSoftMasked)
                | StepPipeline::Shaded(ShadedVariant::ShadowedSoftMasked)
        );
        if want_mask != bound_mask {
            render_pass.set_bind_group(
                2,
                if want_mask {
                    mask_group
                } else {
                    base_shadow_group
                },
                &[],
            );
            bound_mask = want_mask;
        }
        if encode_scene_step(
            render_pass,
            (renderer, samples, shadow),
            step,
            (draws, soft_plans, windows, backdrop),
        ) {
            drew |= 1 << index;
        }
    }
    drew
}

// Draws the half-resolution soft-shadow visibility, unwrapped log-depth, and
// tight-contact mask for opaque interior surfaces in one render pass.
fn encode_half_shadow_mask<C: FrameCommandRecorder>(
    recorder: &mut C,
    renderer: &GpuRenderer,
    map: &ShadowMap,
    mask_size: (u32, u32),
    draws: &[PreparedSurface<'_>],
    soft_plans: &[SoftSurfacePlan<'_>],
) {
    let (Some(depth_pipe), Some(mask_pipe), Some(half_mask)) = (
        renderer.scene_surface_pipeline(ScenePipeline::OpaqueDepth, Multisample::Off),
        renderer.scene_surface_pipeline(ScenePipeline::SoftShadowMask, Multisample::Off),
        map.half_mask(mask_size),
    ) else {
        return;
    };
    let device = &renderer.device;
    let effects = &renderer.effect_renderer;
    let mut mask_pass = recorder.begin_timed_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("Scene Half Shadow Mask"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: &half_mask.color_view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                // Depth bytes (0, 0) decode to 0.0 while written surfaces map into
                // [0.01, 1.0], forcing full-res refinement on empty or scissor edges.
                load: wgpu::LoadOp::Clear(wgpu::Color {
                    r: 1.0,
                    g: 0.0,
                    b: 0.0,
                    a: 0.0,
                }),
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
            view: &half_mask.depth_view,
            depth_ops: Some(wgpu::Operations {
                load: wgpu::LoadOp::Clear(1.0),
                store: wgpu::StoreOp::Discard,
            }),
            stencil_ops: Some(wgpu::Operations {
                load: wgpu::LoadOp::Clear(0),
                store: wgpu::StoreOp::Discard,
            }),
        }),
        ..Default::default()
    });
    mask_pass.set_bind_group(2, &map.group, &[]);
    mask_pass.set_pipeline(depth_pipe);
    for draw in opaque_prepass_draws(draws, soft_plans) {
        if set_half_scissor(&mut mask_pass, draw.scissor, half_mask.size) {
            draw.bind_mask(&mut mask_pass, (device, effects));
            mask_pass.draw_indexed(0..draw.buffers.index_count, 0, 0..1);
        }
    }
    mask_pass.set_pipeline(mask_pipe);
    for (draw, plan) in draws.iter().zip(soft_plans.iter().copied()) {
        if plan.writes_opaque_depth()
            && set_half_scissor(&mut mask_pass, draw.scissor, half_mask.size)
        {
            draw.bind_mask(&mut mask_pass, (device, effects));
            mask_pass.draw_indexed(0..draw.buffers.index_count, 0, 0..1);
        }
    }
}
