// Front-to-back opaque interior depth pre-pass and translucent tail for
// soft-shadowed 3D scenes, letting tile GPUs use early-Z rejection on
// discard-using colour shaders with depth writes disabled.

use cranpose_ui_graphics::space::{Material, Multisample};

use super::{PreparedSurface, ScenePhase, StepPipeline, draw_surfaces, portals::PreparedWindows};
use crate::{
    frame_graph::FrameCommandRecorder,
    render::GpuRenderer,
    scene_pass::{ScenePipeline, ShadedVariant, ShadowMap},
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

fn set_half_scissor(
    pass: &mut wgpu::RenderPass<'_>,
    sc: (u32, u32, u32, u32),
    (hw, hh): (u32, u32),
) -> bool {
    if sc.2 == 0 || sc.3 == 0 {
        return false;
    }
    let x = (sc.0 / 2).min(hw.saturating_sub(1));
    let y = (sc.1 / 2).min(hh.saturating_sub(1));
    let right = (sc.0 + sc.2).div_ceil(2).min(hw);
    let bottom = (sc.1 + sc.3).div_ceil(2).min(hh);
    let w = right.saturating_sub(x).min(hw.saturating_sub(x));
    let h = bottom.saturating_sub(y).min(hh.saturating_sub(y));
    if w == 0 || h == 0 {
        return false;
    }
    pass.set_scissor_rect(x, y, w, h);
    true
}

// Requests the half-resolution mask pipelines and target for a soft-shadow
// scene; false while either pipeline is still compiling or the target cannot be built.
pub(super) fn prepare_soft_shadow_mask(
    renderer: &mut GpuRenderer,
    samples: Multisample,
    page_size: (u32, u32),
) -> bool {
    // Request every required pipeline without short-circuiting so background
    // compilation builds them in parallel on the first frame.
    let depth_samples = renderer
        .scene_surface_pipeline(ScenePipeline::OpaqueDepth, samples)
        .is_some();
    let depth_off = renderer
        .scene_surface_pipeline(ScenePipeline::OpaqueDepth, Multisample::Off)
        .is_some();
    let mask_off = renderer
        .scene_surface_pipeline(ScenePipeline::SoftShadowMask, Multisample::Off)
        .is_some();
    if !(depth_samples && depth_off && mask_off) {
        return false;
    }
    let half_size = (page_size.0.div_ceil(2), page_size.1.div_ceil(2));
    renderer
        .scene_pass
        .ensure_half_shadow_mask(
            &renderer.device,
            renderer.pipelines.composition_format,
            half_size,
        )
        .is_some()
}

// Draws the half-resolution soft-shadow visibility, depth-phase, and
// tight-contact mask for opaque interior surfaces in one render pass.
pub(super) fn encode_half_shadow_mask<C: FrameCommandRecorder>(
    recorder: &mut C,
    renderer: &GpuRenderer,
    map: &ShadowMap,
    draws: &[PreparedSurface<'_>],
    soft_plans: &[SoftSurfacePlan<'_>],
) {
    let (Some(depth_pipe), Some(mask_pipe), Some(half_mask)) = (
        renderer.scene_surface_pipeline(ScenePipeline::OpaqueDepth, Multisample::Off),
        renderer.scene_surface_pipeline(ScenePipeline::SoftShadowMask, Multisample::Off),
        map.half_mask.as_ref(),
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
                // Phase vector (0, 0) in gb guarantees alignment = 0 where no
                // opaque surface drew, forcing full-res refinement on empty/translucent areas.
                load: wgpu::LoadOp::Clear(wgpu::Color {
                    r: 1.0,
                    g: 0.5,
                    b: 0.5,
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
            draw.bind(&mut mask_pass, (device, effects), None);
            mask_pass.draw_indexed(0..draw.buffers.index_count, 0, 0..1);
        }
    }
    mask_pass.set_pipeline(mask_pipe);
    for (draw, plan) in draws.iter().zip(soft_plans.iter().copied()) {
        if plan.writes_opaque_depth()
            && set_half_scissor(&mut mask_pass, draw.scissor, half_mask.size)
        {
            draw.bind(&mut mask_pass, (device, effects), None);
            mask_pass.draw_indexed(0..draw.buffers.index_count, 0, 0..1);
        }
    }
}
