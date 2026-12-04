// Front-to-back opaque interior depth pre-pass and translucent tail for
// soft-shadowed 3D scenes, letting tile GPUs use early-Z rejection on
// discard-using colour shaders with depth writes disabled.

use cranpose_ui_graphics::space::{Material, Multisample};

use super::{PreparedSurface, ScenePhase, StepPipeline, draw_surfaces, portals::PreparedWindows};
use crate::{
    render::GpuRenderer,
    scene_pass::{ScenePipeline, ShadedVariant, ShadowBoundsPipeline},
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ShadowMode {
    Hard,
    Soft,
}

pub(super) fn shadow_pipelines_ready(
    renderer: &GpuRenderer,
    draws: &[PreparedSurface<'_>],
    samples: Multisample,
    mode: ShadowMode,
) -> bool {
    let shadow_kind = match mode {
        ShadowMode::Soft => ScenePipeline::ShadowedSoft,
        ShadowMode::Hard => ScenePipeline::Shadowed,
    };
    let needs_lit_shadow = draws.iter().any(|draw| draw.phase == ScenePhase::Opaque)
        || renderer.pipelines.compiler.is_active();
    let shadowed = !needs_lit_shadow
        || renderer
            .scene_surface_pipeline(shadow_kind, samples)
            .is_some();
    let prepass_ready = mode != ShadowMode::Soft
        || renderer
            .scene_surface_pipeline(ScenePipeline::OpaqueDepth, samples)
            .is_some();
    let bounds_ready = mode != ShadowMode::Soft
        || (renderer
            .scene_shadow_bounds_pipeline(ShadowBoundsPipeline::First)
            .is_some()
            && renderer
                .scene_shadow_bounds_pipeline(ShadowBoundsPipeline::Mip)
                .is_some());
    shadowed && prepass_ready && bounds_ready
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
    Soft { host_depth: HostDepth },
}

impl StepShadow {
    pub(super) fn uses_shadow_map(self) -> bool {
        !matches!(self, Self::None)
    }

    pub(super) fn uses_prepass(self) -> bool {
        matches!(self, Self::Soft { .. })
    }

    pub(super) fn host_depth(self) -> HostDepth {
        match self {
            Self::Soft { host_depth } => host_depth,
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
// once per frame before classifying its depth pass, so the prepass and colour
// pass share both decisions without searching shaders again.
pub(super) fn plan_soft_surfaces<'r>(
    renderer: &'r GpuRenderer,
    draws: &[PreparedSurface<'_>],
    samples: Multisample,
) -> Vec<SoftSurfacePlan<'r>> {
    let lit_soft = renderer.scene_surface_pipeline(ScenePipeline::ShadowedSoft, samples);
    draws
        .iter()
        .map(|draw| plan_one_soft_surface(renderer, draw, samples, lit_soft))
        .collect()
}

fn plan_one_soft_surface<'r>(
    renderer: &'r GpuRenderer,
    draw: &PreparedSurface<'_>,
    samples: Multisample,
    lit_soft: Option<&'r wgpu::RenderPipeline>,
) -> SoftSurfacePlan<'r> {
    let opaque_alpha = draw.held.alpha >= 1.0;
    match draw.phase {
        ScenePhase::Opaque => {
            let Some(pipeline) = lit_soft else {
                return SoftSurfacePlan::None;
            };
            if opaque_alpha {
                SoftSurfacePlan::Opaque {
                    pipeline,
                    shaded: false,
                }
            } else {
                SoftSurfacePlan::Translucent {
                    pipeline,
                    shaded: false,
                }
            }
        }
        ScenePhase::Shaded => {
            let Material::Shaded(shaded) = &draw.held.mesh.surface.material else {
                return SoftSurfacePlan::None;
            };
            let own = draw.shaded.as_ref().and_then(|_| {
                renderer.scene_shaded_surface_pipeline(
                    &shaded.shader,
                    (ShadedVariant::ShadowedSoft, samples),
                )
            });
            if let Some((pipeline, preserves_alpha)) = own {
                return if opaque_alpha && preserves_alpha {
                    SoftSurfacePlan::Opaque {
                        pipeline,
                        shaded: true,
                    }
                } else {
                    SoftSurfacePlan::Translucent {
                        pipeline,
                        shaded: true,
                    }
                };
            }
            let Some(pipeline) = lit_soft else {
                return SoftSurfacePlan::None;
            };
            if opaque_alpha {
                SoftSurfacePlan::Opaque {
                    pipeline,
                    shaded: false,
                }
            } else {
                SoftSurfacePlan::Translucent {
                    pipeline,
                    shaded: false,
                }
            }
        }
        _ => SoftSurfacePlan::None,
    }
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
    shadow_kind: Option<ShadowMode>,
    host_depth: HostDepth,
) -> (StepShadow, StepPipeline, (StepPipeline, ScenePhase)) {
    let step_shadow = match shadow_kind {
        None => StepShadow::None,
        Some(ShadowMode::Hard) => StepShadow::Hard,
        Some(ShadowMode::Soft) => StepShadow::Soft { host_depth },
    };
    let opaque = StepPipeline::Fixed(match shadow_kind {
        Some(ShadowMode::Soft) => ScenePipeline::ShadowedSoft,
        Some(ShadowMode::Hard) => ScenePipeline::Shadowed,
        None => ScenePipeline::Plain,
    });
    let shaded = (
        StepPipeline::Shaded(match shadow_kind {
            Some(ShadowMode::Soft) => ShadedVariant::ShadowedSoft,
            Some(ShadowMode::Hard) => ShadedVariant::Shadowed,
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
