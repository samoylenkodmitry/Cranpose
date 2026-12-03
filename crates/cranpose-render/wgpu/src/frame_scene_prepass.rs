// Front-to-back opaque interior depth pre-pass and translucent tail for
// soft-shadowed 3D scenes, letting tile GPUs use early-Z rejection on
// discard-using colour shaders with depth writes disabled.

use cranpose_ui_graphics::space::{Material, Multisample};

use super::{
    PendingMesh, PreparedSurface, ScenePhase, StepPipeline, draw_surfaces, portals::PreparedWindows,
};
use crate::{
    frame_graph::UniformUpload,
    render::GpuRenderer,
    scene_pass::{ScenePipeline, ShadedShader, ShadedVariant},
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ShadowMode {
    Hard,
    Soft,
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

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SoftSurfacePlan {
    None,
    OpaqueOwn,
    OpaqueLitStandIn,
    TranslucentOwn,
    TranslucentLitStandIn,
}

impl SoftSurfacePlan {
    pub(super) fn writes_opaque_depth(self) -> bool {
        matches!(self, Self::OpaqueOwn | Self::OpaqueLitStandIn)
    }

    pub(super) fn uses_lit_stand_in(self) -> bool {
        matches!(self, Self::OpaqueLitStandIn | Self::TranslucentLitStandIn)
    }

    pub(super) fn is_translucent(self) -> bool {
        matches!(self, Self::TranslucentOwn | Self::TranslucentLitStandIn)
    }
}

// Resolves a surface's soft-shadow shader (or its lit stand-in) before
// classifying depth behaviour so both choices stay fixed across the prepass
// and colour pass of the frame.
pub(super) fn plan_soft_surface(
    renderer: &GpuRenderer,
    phase: ScenePhase,
    held: &PendingMesh,
    shaded_uniform: Option<&UniformUpload>,
    (shadow_mode, samples): (ShadowMode, Multisample),
) -> SoftSurfacePlan {
    if shadow_mode != ShadowMode::Soft {
        return SoftSurfacePlan::None;
    }
    let opaque_alpha = held.alpha >= 1.0;
    match phase {
        ScenePhase::Opaque => {
            if opaque_alpha {
                SoftSurfacePlan::OpaqueOwn
            } else {
                SoftSurfacePlan::TranslucentOwn
            }
        }
        ScenePhase::Shaded => {
            let Material::Shaded(shaded) = &held.mesh.surface.material else {
                return SoftSurfacePlan::None;
            };
            let has_own = shaded_uniform.is_some()
                && renderer
                    .scene_shaded_pipeline(&shaded.shader, (ShadedVariant::ShadowedSoft, samples))
                    .is_some();
            if !has_own {
                return if opaque_alpha {
                    SoftSurfacePlan::OpaqueLitStandIn
                } else {
                    SoftSurfacePlan::TranslucentLitStandIn
                };
            }
            let preserves_alpha = renderer
                .scene_pass
                .shaded(&shaded.shader)
                .is_some_and(ShadedShader::preserves_alpha);
            if opaque_alpha && preserves_alpha {
                SoftSurfacePlan::OpaqueOwn
            } else {
                SoftSurfacePlan::TranslucentOwn
            }
        }
        _ => SoftSurfacePlan::None,
    }
}

// Front-to-back iterator of surfaces whose opaque interior depth is written
// before soft-shadow shading.
pub(super) fn opaque_prepass_draws<'d>(
    draws: &'d [PreparedSurface<'d>],
) -> impl Iterator<Item = &'d PreparedSurface<'d>> {
    draws
        .iter()
        .rev()
        .filter(|draw| draw.soft_plan.writes_opaque_depth())
}

pub(super) fn phase_draws<'d>(
    draws: &'d [PreparedSurface<'d>],
    phase: ScenePhase,
    shadow: StepShadow,
) -> impl Iterator<Item = &'d PreparedSurface<'d>> {
    let soft_prepass = shadow.uses_prepass();
    draws.iter().filter(move |draw| {
        draw.phase == phase
            && (!soft_prepass
                || !matches!(phase, ScenePhase::Opaque | ScenePhase::Shaded)
                || draw.soft_plan.writes_opaque_depth())
    })
}

pub(super) fn step_is_empty(
    draws: &[PreparedSurface<'_>],
    (kind, phase): (StepPipeline, ScenePhase),
    (shadow, windows): (StepShadow, Option<&PreparedWindows>),
) -> bool {
    let soft_prepass = shadow.uses_prepass();
    match kind {
        StepPipeline::OpaqueDepth => !soft_prepass || opaque_prepass_draws(draws).next().is_none(),
        StepPipeline::TranslucentSoft => !soft_prepass || !has_translucent_soft(draws),
        StepPipeline::Portals(_) => windows.is_none(),
        _ => phase_draws(draws, phase, shadow).next().is_none(),
    }
}

pub(super) fn draw_opaque_prepass<'d>(
    render_pass: &mut wgpu::RenderPass<'_>,
    (renderer, samples): (&GpuRenderer, Multisample),
    draws: &'d [PreparedSurface<'d>],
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
        opaque_prepass_draws(draws),
        (device, backdrop),
    );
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

pub(super) fn has_translucent_soft(draws: &[PreparedSurface<'_>]) -> bool {
    draws.iter().any(|draw| draw.soft_plan.is_translucent())
}

// Draws soft-shadowed surfaces excluded from `OpaqueDepth` (layer alpha < 1 or
// shaders that may lower alpha) in back-to-front order after opaque surfaces.
pub(super) fn draw_translucent_soft<'d>(
    render_pass: &mut wgpu::RenderPass<'_>,
    (renderer, samples, host_depth): (&GpuRenderer, Multisample, HostDepth),
    draws: &'d [PreparedSurface<'d>],
    (device, backdrop): (&wgpu::Device, Option<&wgpu::BindGroup>),
) {
    let effects = &renderer.effect_renderer;
    let lit_soft = renderer.scene_surface_pipeline(ScenePipeline::ShadowedSoft, samples);
    for draw in draws.iter().filter(|draw| draw.soft_plan.is_translucent()) {
        let (pipeline, shaded) = match draw.phase {
            ScenePhase::Shaded if !draw.soft_plan.uses_lit_stand_in() => {
                match draw.shaded_pipeline(renderer, (ShadedVariant::ShadowedSoft, samples)) {
                    Some(own) => (Some(own), true),
                    None => (lit_soft, false),
                }
            }
            ScenePhase::Shaded | ScenePhase::Opaque => (lit_soft, false),
            _ => continue,
        };
        let Some(pipeline) = pipeline else {
            continue;
        };
        render_pass.set_pipeline(pipeline);
        let (x, y, width, height) = draw.scissor;
        render_pass.set_scissor_rect(x, y, width, height);
        draw.bind(render_pass, (device, effects), backdrop);
        if shaded {
            draw.bind_shaded(render_pass);
        }
        render_pass.draw_indexed(0..draw.buffers.index_count, 0, 0..1);
    }
    if host_depth == HostDepth::Present
        && samples == Multisample::Off
        && let Some(depth_pipeline) = renderer.scene_surface_pipeline(ScenePipeline::Depth, samples)
    {
        render_pass.set_pipeline(depth_pipeline);
        for draw in draws.iter().filter(|draw| draw.soft_plan.is_translucent()) {
            let (x, y, width, height) = draw.scissor;
            render_pass.set_scissor_rect(x, y, width, height);
            draw.bind(render_pass, (device, effects), backdrop);
            render_pass.draw_indexed(0..draw.buffers.index_count, 0, 0..1);
        }
    }
}
