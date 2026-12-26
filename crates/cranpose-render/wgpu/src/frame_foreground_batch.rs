// Dependency-level foreground pass batching: resolves isolated foreground
// layers bottom-up so each dependency level shares render passes instead of
// encoding one pass per layer.

use cranpose_render_common::{graph::CachePolicy, raster_cache::LayerRasterCacheKey};
use cranpose_ui_graphics::RenderEffect;

use super::{
    ChildFrame, CompositeSource, DeviceRect, Event, FrameExecutor, LayerPass, Resolved,
    ResolvedComposite, SourceDecision, SurfacePlan, SurfaceRender, Window, child_surface_bound,
    clip_to_placeholder, composite_z, composites_nothing, draws_nothing,
    effect_batch::{EffectOutcome, EffectWork},
    ensure_sorted_by_key,
    flat_children::{SurfaceBatchMember, SurfaceStorage, can_read_atlas_surface},
    kept_shader_batch::{FilledShader, KeptShaderFill},
    shader_layers::shader_only_place,
    shader_place::{ShaderPlace, ShaderPlacement},
    surface_sources::ForegroundPlanScratch,
};
use crate::{
    collect::ChildLayer,
    frame_graph::FrameCommandRecorder,
    pending_pipelines::RetainedPixels,
    render::admission_gate::AdmissionGate,
    scenes::{LayerIndex, SceneView},
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum NestingPlan {
    FlatOnly,
    FlattenNested,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PlacementMode {
    InPlace,
    Isolated,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SurfaceBatchScope {
    Single,
    SharedAtlas,
}

struct DirectSurfaceCandidate<'a> {
    index: usize,
    layer: SceneView<'a>,
    child: &'a ChildLayer,
    scale: f32,
    frame: ChildFrame,
    visible: DeviceRect,
    shown: DeviceRect,
    mode: PlacementMode,
    scope: SurfaceBatchScope,
}

impl DirectSurfaceCandidate<'_> {
    fn node(&self, kind: FgNodeKind) -> FgNode {
        FgNode {
            layer: self.layer.layer(),
            parent: None,
            child_index: self.index,
            scale: self.scale,
            frame: self.frame,
            visible: self.visible,
            shown: self.shown,
            level: 0,
            kind,
        }
    }
}

pub(super) struct FgNode {
    // The layer the child is a child of.
    pub(super) layer: LayerIndex,
    pub(super) parent: Option<usize>,
    pub(super) child_index: usize,
    scale: f32,
    frame: ChildFrame,
    visible: DeviceRect,
    shown: DeviceRect,
    level: usize,
    pub(super) kind: FgNodeKind,
}

pub(super) enum FgNodeKind {
    ShaderOnly(ShaderPlace),
    CachedComposite(usize),
    CachedSurface(SurfaceRender),
    Surface {
        plan: SurfacePlan,
        retain: Option<LayerRasterCacheKey>,
        storage: SurfaceStorage,
        sub_children: Vec<usize>,
    },
    Done,
}

// Whether `child`, a child of `layer`, holds plain content.
fn is_plain_content_container(layer: SceneView<'_>, child: &ChildLayer) -> bool {
    let content = layer.content(child);
    !layer.reads_backdrop(child)
        && layer.mesh(child).is_empty()
        && content.backdrop_layers().is_empty()
        && content.effect_layers().is_empty()
        && content.shadow_draws().is_empty()
}

// The children of `layer` and of their content that composite anything.
fn count_batch_nodes(layer: SceneView<'_>) -> usize {
    layer.children().iter().fold(0usize, |total, child| {
        if composites_nothing(layer, child) {
            total
        } else {
            total + 1 + count_batch_nodes(layer.content(child))
        }
    })
}

fn nested_window(plan: &SurfacePlan) -> Window {
    Window {
        bounds: DeviceRect {
            x: plan.surface_rect.x,
            y: plan.surface_rect.y,
            width: plan.width as f32,
            height: plan.height as f32,
        },
        parts: None,
    }
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "foreground pass batching in its file"
)]
impl<C: FrameCommandRecorder> FrameExecutor<'_, '_, C> {
    // Resolves isolated foreground layers bottom-up by dependency level into
    // shared surface, kept-shader, and effect atlas passes ahead of their z.
    fn skip_direct_child(pass: &LayerPass<'_>, child: &ChildLayer) -> bool {
        child.z_index < pass.start_z
            || !pass.layer.mesh(child).is_empty()
            || composites_nothing(pass.layer, child)
    }

    pub(super) fn resolve_foreground_batches(
        &mut self,
        pass: &mut LayerPass<'_>,
        events: &[(usize, Event)],
    ) -> Result<(), String> {
        let layer = pass.layer;
        if layer.children().len() < 2 {
            return Ok(());
        }
        let scale = pass.scale;
        let target = pass.window();
        let mut nested_containers = 0usize;
        let mut isolated_flat = 0usize;
        let mut isolated_nested = 0usize;
        let mut direct_candidates = 0usize;
        for (_, event) in events {
            let &Event::Child(index) = event else {
                continue;
            };
            let child = &layer.children()[index];
            if Self::skip_direct_child(pass, child) {
                continue;
            }
            direct_candidates += 1;
            if is_plain_content_container(layer, child) && can_read_atlas_surface(layer, child) {
                let content = layer.content(child);
                if content.children().is_empty() {
                    if !pass.can_draw_in_place(child) {
                        isolated_flat += 1;
                    }
                } else if self.can_batch_nested_children(content, scale * child.surface_scale) {
                    nested_containers += 1;
                    if !pass.can_draw_in_place(child) {
                        isolated_nested += 1;
                    }
                }
            }
        }
        if direct_candidates == 0 {
            return Ok(());
        }
        let nesting = if nested_containers >= 2 {
            NestingPlan::FlattenNested
        } else {
            NestingPlan::FlatOnly
        };
        let isolated_surfaces = if nesting == NestingPlan::FlattenNested {
            isolated_flat + isolated_nested
        } else {
            isolated_flat
        };
        let scope = if isolated_surfaces >= 2 {
            SurfaceBatchScope::SharedAtlas
        } else {
            SurfaceBatchScope::Single
        };

        let mut resolved = std::mem::take(pass.resolved);
        resolved.clear();
        resolved.resize_with(layer.children().len(), || None);
        let node_cap = if nesting == NestingPlan::FlattenNested {
            count_batch_nodes(layer)
        } else {
            direct_candidates
        };
        let mut plan = std::mem::take(&mut self.renderer.stage_side_scratch.foreground.plan);
        plan.clear();
        if node_cap > plan.nodes.capacity() {
            plan.nodes.reserve(node_cap);
        }
        for (_, event) in events {
            let &Event::Child(index) = event else {
                continue;
            };
            let child = &layer.children()[index];
            if !Self::skip_direct_child(pass, child) {
                self.plan_direct_child(
                    pass,
                    (index, child, scale, &target, nesting, scope),
                    &mut resolved,
                    &mut plan,
                );
            }
        }

        let run = if plan.nodes.is_empty() {
            Ok(())
        } else {
            self.execute_foreground_tree(layer, &mut plan, &mut resolved, pass.blur_batch)
        };
        plan.clear();
        self.renderer.stage_side_scratch.foreground.plan = plan;
        *pass.resolved = resolved;
        run
    }

    // Whether the children of `content`, drawn at `scale`, and theirs batch.
    fn can_batch_nested_children(&mut self, content: SceneView<'_>, scale: f32) -> bool {
        content.children().iter().all(|child| {
            if composites_nothing(content, child) {
                return true;
            }
            if self.child_is_heavy((content, child), scale) {
                return false;
            }
            if let Some(RenderEffect::Shader { shader }) = content.effect(child)
                && draws_nothing(content.content(child))
                && content.backdrop(child).is_none()
                && self.shader_only_atlas_eligible(shader)
            {
                return true;
            }
            !child.in_place
                && is_plain_content_container(content, child)
                && can_read_atlas_surface(content, child)
                && self
                    .can_batch_nested_children(content.content(child), scale * child.surface_scale)
        })
    }

    fn plan_direct_child<'a>(
        &mut self,
        pass: &LayerPass<'a>,
        (index, child, scale, target, nesting, scope): (
            usize,
            &'a ChildLayer,
            f32,
            &Window,
            NestingPlan,
            SurfaceBatchScope,
        ),
        resolved: &mut [Option<Resolved>],
        plan_scratch: &mut ForegroundPlanScratch,
    ) {
        let layer = pass.layer;
        if self.child_is_heavy((layer, child), scale) {
            return;
        }
        let frame = ChildFrame::of(child, scale, target);
        let Some(visible) = frame.visible else {
            return;
        };
        if let Some(place) = self.plan_shader_only((layer, child), scale, &frame, visible) {
            if self.shader_only_needs_atlas((layer, child), &place) {
                plan_scratch.nodes.push(FgNode {
                    layer: layer.layer(),
                    parent: None,
                    child_index: index,
                    scale,
                    frame,
                    visible,
                    shown: visible,
                    level: 0,
                    kind: FgNodeKind::ShaderOnly(place),
                });
            }
            return;
        }
        if !is_plain_content_container(layer, child) {
            return;
        }
        let shown = child_surface_bound(child, frame.snap, scale, target).unwrap_or(visible);
        let mode = if pass.can_draw_in_place(child) {
            PlacementMode::InPlace
        } else {
            PlacementMode::Isolated
        };
        let candidate = DirectSurfaceCandidate {
            index,
            layer,
            child,
            scale,
            frame,
            visible,
            shown,
            mode,
            scope,
        };
        let content = layer.content(child);
        if content.children().is_empty() {
            self.plan_flat_leaf(&candidate, resolved, &mut plan_scratch.nodes);
            return;
        }
        if nesting != NestingPlan::FlattenNested
            || !can_read_atlas_surface(layer, child)
            || !self.can_batch_nested_children(content, scale * child.surface_scale)
        {
            return;
        }
        let Some(plan) = self.direct_surface_plan(&candidate, resolved) else {
            return;
        };
        let Some(parent_id) =
            self.plan_direct_surface(&candidate, plan, resolved, &mut plan_scratch.nodes)
        else {
            return;
        };
        let child_window = nested_window(&plan);
        let (sub_children, max_sub_level) = self.plan_nested_children(
            parent_id,
            content,
            plan.surface_scale,
            &child_window,
            plan_scratch,
        );
        let level = if sub_children.is_empty() {
            0
        } else {
            max_sub_level + 1
        };
        plan_scratch.nodes[parent_id].level = level;
        if let FgNodeKind::Surface {
            sub_children: slot, ..
        } = &mut plan_scratch.nodes[parent_id].kind
        {
            *slot = sub_children;
        }
    }

    fn direct_surface_plan(
        &self,
        candidate: &DirectSurfaceCandidate<'_>,
        resolved: &mut [Option<Resolved>],
    ) -> Option<SurfacePlan> {
        let Some(plan) = SurfacePlan::of(
            (candidate.layer, candidate.child),
            candidate.scale,
            candidate.frame.grid,
            candidate.shown,
            self.surface_budget(),
        ) else {
            resolved[candidate.index] = Some(match candidate.mode {
                PlacementMode::InPlace => Resolved::InPlace,
                PlacementMode::Isolated => Resolved::Surface(None),
            });
            return None;
        };
        Some(plan)
    }

    #[inline(never)]
    fn resolve_cached_shader_candidate(
        &mut self,
        candidate: &DirectSurfaceCandidate<'_>,
        plan: &SurfacePlan,
        resolved: &mut [Option<Resolved>],
    ) -> bool {
        let Some(composite) = self.try_cached_direct_shader_effect(
            (candidate.layer, candidate.child),
            plan,
            candidate.frame.snap,
            candidate.shown,
            candidate.visible,
            candidate.scale,
        ) else {
            return false;
        };
        resolved[candidate.index] = Some(Resolved::Composite(Some(composite)));
        true
    }

    fn plan_direct_surface(
        &mut self,
        candidate: &DirectSurfaceCandidate<'_>,
        plan: SurfacePlan,
        resolved: &mut [Option<Resolved>],
        nodes: &mut Vec<FgNode>,
    ) -> Option<usize> {
        if self.resolve_cached_shader_candidate(candidate, &plan, resolved) {
            return None;
        }
        let gate = self.batch_admission_gate(candidate.mode, candidate.scope);
        match self.source_decision((candidate.layer, candidate.child), &plan, gate) {
            SourceDecision::Cached(surface) => {
                nodes.push(candidate.node(FgNodeKind::CachedSurface(surface)));
                None
            }
            SourceDecision::Render(None) if candidate.mode == PlacementMode::InPlace => {
                resolved[candidate.index] = Some(Resolved::InPlace);
                None
            }
            SourceDecision::Render(retain) => {
                let id = nodes.len();
                nodes.push(candidate.node(FgNodeKind::Surface {
                    plan,
                    retain,
                    storage: SurfaceStorage::Atlas,
                    sub_children: Vec::new(),
                }));
                Some(id)
            }
        }
    }

    fn plan_flat_leaf(
        &mut self,
        candidate: &DirectSurfaceCandidate<'_>,
        resolved: &mut [Option<Resolved>],
        nodes: &mut Vec<FgNode>,
    ) {
        let Some(plan) = self.direct_surface_plan(candidate, resolved) else {
            return;
        };
        if !can_read_atlas_surface(candidate.layer, candidate.child) {
            if self.resolve_cached_shader_candidate(candidate, &plan, resolved) {
                return;
            }
            if let Some(RenderEffect::Shader { shader }) = candidate.layer.effect(candidate.child)
                && self.shader_only_atlas_eligible(shader)
            {
                match self.source_decision(
                    (candidate.layer, candidate.child),
                    &plan,
                    AdmissionGate::rendered,
                ) {
                    SourceDecision::Cached(surface) if surface.region.is_none() => {
                        nodes.push(candidate.node(FgNodeKind::CachedSurface(surface)));
                    }
                    SourceDecision::Cached(_) => {}
                    SourceDecision::Render(retain) => {
                        nodes.push(candidate.node(FgNodeKind::Surface {
                            plan,
                            retain,
                            storage: SurfaceStorage::Standalone,
                            sub_children: Vec::new(),
                        }));
                    }
                }
            }
            return;
        }
        self.plan_direct_surface(candidate, plan, resolved, nodes);
    }

    // Plans the children of `content`, the content of the node at
    // `parent_id`.
    fn plan_nested_children(
        &mut self,
        parent_id: usize,
        content: SceneView<'_>,
        scale: f32,
        target: &Window,
        plan_scratch: &mut ForegroundPlanScratch,
    ) -> (Vec<usize>, usize) {
        let mut sub_children = Vec::with_capacity(content.children().len());
        let mut max_level = 0;
        let budget = self.surface_budget();
        for (child_index, child) in content.children().iter().enumerate() {
            if composites_nothing(content, child) {
                continue;
            }
            let frame = ChildFrame::of(child, scale, target);
            let Some(visible) = frame.visible else {
                continue;
            };
            let pair = (content, child);
            let node = |shown, kind| FgNode {
                layer: content.layer(),
                parent: Some(parent_id),
                child_index,
                scale,
                frame,
                visible,
                shown,
                level: 0,
                kind,
            };
            if let Some(place) = self.plan_shader_only(pair, scale, &frame, visible) {
                sub_children.push(plan_scratch.nodes.len());
                plan_scratch
                    .nodes
                    .push(node(visible, FgNodeKind::ShaderOnly(place)));
                continue;
            }
            let shown = child_surface_bound(child, frame.snap, scale, target).unwrap_or(visible);
            let Some(plan) = SurfacePlan::of(pair, scale, frame.grid, shown, budget) else {
                continue;
            };
            if let Some(composite) =
                self.try_cached_direct_shader_effect(pair, &plan, frame.snap, shown, visible, scale)
            {
                let cached_index = plan_scratch.cached_composites.len();
                plan_scratch.cached_composites.push(Some(composite));
                sub_children.push(plan_scratch.nodes.len());
                plan_scratch
                    .nodes
                    .push(node(shown, FgNodeKind::CachedComposite(cached_index)));
                continue;
            }
            match self.source_decision(pair, &plan, self.nested_admission_gate()) {
                SourceDecision::Cached(surface) => {
                    sub_children.push(plan_scratch.nodes.len());
                    plan_scratch
                        .nodes
                        .push(node(shown, FgNodeKind::CachedSurface(surface)));
                }
                SourceDecision::Render(retain) => {
                    let id = plan_scratch.nodes.len();
                    plan_scratch.nodes.push(node(
                        shown,
                        FgNodeKind::Surface {
                            plan,
                            retain,
                            storage: SurfaceStorage::Atlas,
                            sub_children: Vec::new(),
                        },
                    ));
                    let grandchildren = content.content(child);
                    let level = if grandchildren.children().is_empty() {
                        0
                    } else {
                        let child_window = nested_window(&plan);
                        let (grand, grand_max) = self.plan_nested_children(
                            id,
                            grandchildren,
                            plan.surface_scale,
                            &child_window,
                            plan_scratch,
                        );
                        let has_grand = !grand.is_empty();
                        if let FgNodeKind::Surface {
                            sub_children: slot, ..
                        } = &mut plan_scratch.nodes[id].kind
                        {
                            *slot = grand;
                        }
                        if has_grand { grand_max + 1 } else { 0 }
                    };
                    plan_scratch.nodes[id].level = level;
                    max_level = max_level.max(level);
                    sub_children.push(id);
                }
            }
        }
        (sub_children, max_level)
    }

    #[inline(never)]
    fn plan_shader_only(
        &mut self,
        (layer, child): (SceneView<'_>, &ChildLayer),
        scale: f32,
        frame: &ChildFrame,
        visible: DeviceRect,
    ) -> Option<ShaderPlace> {
        let effect = layer.effect(child)?;
        let RenderEffect::Shader { shader } = effect else {
            return None;
        };
        if !draws_nothing(layer.content(child)) || !self.shader_only_atlas_eligible(shader) {
            return None;
        }
        let budget = self.surface_budget();
        shader_only_place(
            (layer, child),
            effect,
            shader,
            scale,
            frame,
            visible,
            budget,
        )
    }

    fn shader_only_needs_atlas(
        &mut self,
        (layer, child): (SceneView<'_>, &ChildLayer),
        place: &ShaderPlace,
    ) -> bool {
        if child.cache_policy == CachePolicy::Offscreen
            || matches!(place.placement, ShaderPlacement::Projected { .. })
        {
            return true;
        }
        match layer.effect(child) {
            Some(RenderEffect::Shader { shader }) => {
                !self.shader_tail_composites(child, shader, place.size)
            }
            _ => false,
        }
    }

    fn nested_admission_gate(&self) -> fn(LayerRasterCacheKey) -> AdmissionGate {
        self.batch_admission_gate(PlacementMode::Isolated, SurfaceBatchScope::SharedAtlas)
    }

    fn batch_admission_gate(
        &self,
        mode: PlacementMode,
        scope: SurfaceBatchScope,
    ) -> fn(LayerRasterCacheKey) -> AdmissionGate {
        if mode == PlacementMode::InPlace {
            AdmissionGate::drawn_in_place
        } else if scope == SurfaceBatchScope::Single || self.renderer.copy_free.is_mapped() {
            AdmissionGate::rendered
        } else {
            AdmissionGate::copied_out_of_atlas
        }
    }

    fn execute_foreground_tree(
        &mut self,
        root: SceneView<'_>,
        plan: &mut ForegroundPlanScratch,
        resolved: &mut [Option<Resolved>],
        blur_batch: &mut super::surface_sources::BlurBatchScratch,
    ) -> Result<(), String> {
        let nodes = &mut plan.nodes;
        let cached_composites = &mut plan.cached_composites;
        let max_level = nodes.iter().map(|node| node.level).max().unwrap_or(0);
        let mut node_composites = std::mem::take(&mut blur_batch.fg_node_composites);
        let mut node_pixels = std::mem::take(&mut blur_batch.fg_node_pixels);
        let mut level_ids = std::mem::take(&mut blur_batch.fg_level_ids);
        let mut surfaces = std::mem::take(&mut blur_batch.fg_surfaces);
        node_composites.clear();
        node_composites.resize_with(nodes.len(), || None);
        node_pixels.clear();
        node_pixels.resize(nodes.len(), RetainedPixels::Final);
        let run = (|| -> Result<(), String> {
            for level in 0..=max_level {
                level_ids.clear();
                level_ids.extend(
                    nodes
                        .iter()
                        .enumerate()
                        .filter_map(|(id, node)| (node.level == level).then_some(id)),
                );
                if level_ids.is_empty() {
                    continue;
                }
                let shader_plan = self.plan_shader_only_level(
                    (root, nodes),
                    &level_ids,
                    resolved,
                    &mut node_composites,
                    &mut node_pixels,
                );
                let mut filled_shaders = Vec::new();
                surfaces.clear();
                self.resolve_surface_level(
                    (root, nodes, cached_composites),
                    &level_ids,
                    (&shader_plan.fills, &mut filled_shaders),
                    (&mut node_composites, &node_pixels),
                    &mut surfaces,
                    blur_batch,
                )?;
                if !shader_plan.is_empty() {
                    self.finish_shader_only_level(
                        (root, nodes),
                        &shader_plan,
                        &mut filled_shaders,
                        (resolved, &mut node_composites, &mut node_pixels),
                        blur_batch,
                    )?;
                }
                self.resolve_effect_level(
                    (root, nodes),
                    &mut surfaces,
                    resolved,
                    &mut node_composites,
                    &mut node_pixels,
                    blur_batch,
                )?;
            }
            Ok(())
        })();
        surfaces.clear();
        level_ids.clear();
        node_pixels.clear();
        node_composites.clear();
        blur_batch.fg_surfaces = surfaces;
        blur_batch.fg_level_ids = level_ids;
        blur_batch.fg_node_pixels = node_pixels;
        blur_batch.fg_node_composites = node_composites;
        run
    }

    #[inline(never)]
    fn resolve_surface_level(
        &mut self,
        (root, nodes, cached_composites): (
            SceneView<'_>,
            &mut [FgNode],
            &mut [Option<ResolvedComposite>],
        ),
        level_ids: &[usize],
        shader_fills: (&[KeptShaderFill<'_>], &mut Vec<Option<FilledShader>>),
        (node_composites, node_pixels): (&mut [Option<ResolvedComposite>], &[RetainedPixels]),
        results: &mut Vec<(usize, SurfaceRender)>,
        blur_batch: &mut super::surface_sources::BlurBatchScratch,
    ) -> Result<(), String> {
        let mut batch =
            std::mem::take(&mut self.renderer.stage_side_scratch.foreground.fg_surface_batch);
        let mut member_composites = std::mem::take(
            &mut self
                .renderer
                .stage_side_scratch
                .foreground
                .fg_member_composites,
        );
        batch.clear();
        member_composites.clear();
        for &id in level_ids {
            let node = &mut nodes[id];
            match std::mem::replace(&mut node.kind, FgNodeKind::Done) {
                FgNodeKind::CachedComposite(cached_index) => {
                    node_composites[id] = cached_composites[cached_index].take();
                }
                FgNodeKind::CachedSurface(surface) => {
                    results.push((id, surface));
                }
                FgNodeKind::Surface {
                    plan,
                    retain,
                    storage,
                    sub_children,
                } => {
                    let comp_start = member_composites.len();
                    let mut child_pixels = RetainedPixels::Final;
                    for sub_id in sub_children {
                        if let Some(composite) = node_composites[sub_id].take() {
                            member_composites.push(composite);
                        }
                        child_pixels = child_pixels.with(&node_pixels[sub_id]);
                    }
                    let comp_end = member_composites.len();
                    ensure_sorted_by_key(&mut member_composites[comp_start..comp_end], composite_z);
                    batch.push(SurfaceBatchMember {
                        index: id,
                        layer: node.layer,
                        child_index: node.child_index,
                        plan,
                        retain,
                        storage,
                        composites: comp_start..comp_end,
                        child_pixels,
                    });
                }
                other @ (FgNodeKind::ShaderOnly(_) | FgNodeKind::Done) => {
                    node.kind = other;
                }
            }
        }
        let result = if batch.is_empty() {
            Ok(())
        } else {
            self.render_surface_batch(
                root,
                (&mut batch, &member_composites),
                shader_fills,
                results,
                blur_batch,
            )
        };
        batch.clear();
        member_composites.clear();
        self.renderer
            .stage_side_scratch
            .foreground
            .fg_member_composites = member_composites;
        self.renderer.stage_side_scratch.foreground.fg_surface_batch = batch;
        result
    }

    #[inline(never)]
    fn resolve_effect_level(
        &mut self,
        (root, nodes): (SceneView<'_>, &[FgNode]),
        surfaces: &mut Vec<(usize, SurfaceRender)>,
        resolved: &mut [Option<Resolved>],
        node_composites: &mut [Option<ResolvedComposite>],
        node_pixels: &mut [RetainedPixels],
        blur_batch: &mut super::surface_sources::BlurBatchScratch,
    ) -> Result<(), String> {
        let mut effect_work =
            std::mem::take(&mut self.renderer.stage_side_scratch.foreground.fg_effect_work);
        effect_work.clear();
        for (id, surface) in surfaces.drain(..) {
            let node = &nodes[id];
            let (parent, child) = root.child_of(node.layer, node.child_index);
            node_pixels[id] = surface.pixels.clone();
            if parent.effect(child).is_some() {
                effect_work.push(EffectWork {
                    node: id,
                    layer: node.layer,
                    child_index: node.child_index,
                    surface,
                    frame: node.frame,
                    visible: node.visible,
                    shown: node.shown,
                    scale: node.scale,
                });
            } else if node.parent.is_some() {
                let item = EffectWork {
                    node: id,
                    layer: node.layer,
                    child_index: node.child_index,
                    surface,
                    frame: node.frame,
                    visible: node.visible,
                    shown: node.shown,
                    scale: node.scale,
                };
                let source = item.surface.source.clone();
                let region = item.surface.region;
                node_composites[id] = self.composite_effect_surface((root, &item), source, region);
            } else {
                resolved[node.child_index] = Some(Resolved::Surface(Some(surface)));
            }
        }
        let result = if effect_work.is_empty() {
            Ok(())
        } else {
            self.apply_level_effects(
                (root, nodes),
                &mut effect_work,
                (resolved, node_composites),
                blur_batch,
            )
        };
        effect_work.clear();
        self.renderer.stage_side_scratch.foreground.fg_effect_work = effect_work;
        result
    }

    // Out of line: most levels have no effect to apply.
    #[inline(never)]
    fn apply_level_effects(
        &mut self,
        (root, nodes): (SceneView<'_>, &[FgNode]),
        effect_work: &mut Vec<EffectWork>,
        (resolved, node_composites): (&mut [Option<Resolved>], &mut [Option<ResolvedComposite>]),
        blur_batch: &mut super::surface_sources::BlurBatchScratch,
    ) -> Result<(), String> {
        let mut outcomes = std::mem::take(&mut blur_batch.outcomes);
        let run = self
            .resolve_effect_batch(root, effect_work, blur_batch, &mut outcomes)
            .and_then(|()| {
                if outcomes.iter().any(Option::is_none) {
                    for (item, outcome) in effect_work.drain(..).zip(outcomes.drain(..)) {
                        let id = item.node;
                        let node = &nodes[id];
                        match outcome {
                            Some(EffectOutcome::Composite(composite)) => {
                                if node.parent.is_some() {
                                    node_composites[id] = composite;
                                } else {
                                    resolved[node.child_index] =
                                        Some(Resolved::Composite(composite));
                                }
                            }
                            None => {
                                if node.parent.is_some() {
                                    node_composites[id] =
                                        self.resolve_nested_fallback(root, node, item.surface)?;
                                } else {
                                    resolved[node.child_index] =
                                        Some(Resolved::Surface(Some(item.surface)));
                                }
                            }
                        }
                    }
                } else {
                    for (item, outcome) in effect_work.iter().zip(outcomes.iter_mut()) {
                        let id = item.node;
                        let node = &nodes[id];
                        if let Some(EffectOutcome::Composite(composite)) = outcome.take() {
                            if node.parent.is_some() {
                                node_composites[id] = composite;
                            } else {
                                resolved[node.child_index] = Some(Resolved::Composite(composite));
                            }
                        }
                    }
                }
                Ok(())
            });
        outcomes.clear();
        blur_batch.outcomes = outcomes;
        run
    }

    #[inline(never)]
    fn resolve_nested_fallback(
        &mut self,
        root: SceneView<'_>,
        node: &FgNode,
        mut surface: SurfaceRender,
    ) -> Result<Option<ResolvedComposite>, String> {
        let (parent, child) = root.child_of(node.layer, node.child_index);
        let z = child.z_index;
        let (source, waiting) = match self.surface_through_effect(
            (child, parent.effect(child)),
            &mut surface,
            node.frame.snap,
            z,
            node.scale,
            node.shown,
        )? {
            super::ThroughEffect::Tail(composite) => return Ok(Some(composite)),
            super::ThroughEffect::Source { source, waiting } => (source, waiting),
        };
        let item = EffectWork {
            node: 0,
            layer: node.layer,
            child_index: node.child_index,
            surface,
            frame: node.frame,
            visible: node.visible,
            shown: node.shown,
            scale: node.scale,
        };
        Ok(self.finish_surface_composite((root, &item), source, waiting))
    }

    pub(super) fn finish_surface_composite(
        &mut self,
        (root, item): (SceneView<'_>, &EffectWork),
        source: CompositeSource,
        waiting: Option<&RenderEffect>,
    ) -> Option<ResolvedComposite> {
        let (layer, child) = root.child_of(item.layer, item.child_index);
        if let Some(effect) = waiting.filter(|_| draws_nothing(layer.content(child))) {
            return self.empty_layer_placeholder(
                child,
                effect,
                item.frame.dest,
                item.visible,
                item.frame.snap,
                item.scale,
            );
        }
        let region = item.surface.region;
        let mut composite = self.composite_effect_surface((root, item), source, region);
        if let Some(composite) = composite.as_mut() {
            clip_to_placeholder(composite, waiting, item.frame.dest, item.scale);
        }
        composite
    }
}
