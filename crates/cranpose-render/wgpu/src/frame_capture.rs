// Capture pass segment assembly and page-flush skip decisions for small
// overlapping backdrop stages and translated backdrop-reading child layers.

use std::rc::Rc;

use cranpose_ui_graphics::{BlendMode, Point};

use super::{
    Beneath, BeneathSegment, CaptureRegion, ChildFrame, ChildLayer, DeviceRect, FrameExecutor,
    LayerPass, Page, PageBase, PagePlacement, PendingBackdrop, SurfaceBudget, SurfacePlan,
    child_surface_bound, composite_coverage, composite_z, draw_op_z, ensure_sorted_by_key,
    filtered_ops_in_range,
    page_flush::awaited_page_fill,
    region_offset, shaded_backdrop,
    stage_plan::{StagePlanScratch, stage_has_direct_gradient_blur_atlas},
    surface_sources,
};
use crate::{
    draw_pass::{
        FirstRun, PassTarget, ResolvedComposite, ResolvedCompositeKind, op_draw_bounds,
        pass_segment::{CompositesSpan, OpsSpan, PassSegmentScratch, PassSegmentSpec},
        segment_draws_anything,
    },
    frame_graph::FrameCommandRecorder,
    geometry::SegmentTransform,
    scene::DrawOp,
    scenes::{LayerIndex, SceneView},
};

fn has_unflushed_ops_touching(
    pass: &LayerPass<'_>,
    z: usize,
    mut touches: impl FnMut(DeviceRect) -> bool,
) -> bool {
    if pass
        .in_place
        .iter()
        .any(|&index| pass.layer.children()[index].z_index < z)
    {
        return true;
    }
    let scale = pass.scale;
    let op_touches = |op: &DrawOp, touches: &mut dyn FnMut(DeviceRect) -> bool| {
        op_draw_bounds(pass.layer, *op, scale)
            .is_some_and(|bounds| touches(DeviceRect::from_logical(bounds, scale).expand(1.0)))
    };
    if pass
        .deferred
        .iter()
        .take_while(|op| op.z_index() < z)
        .any(|op| op_touches(op, &mut touches))
    {
        return true;
    }
    filtered_ops_in_range(pass.layer.draw_ops(), pass.drawn_z, z, pass.excluded)
        .iter()
        .any(|op| op_touches(op, &mut touches))
}

fn contains_rect(outer: DeviceRect, inner: DeviceRect) -> bool {
    inner.x >= outer.x
        && inner.y >= outer.y
        && inner.x + inner.width <= outer.x + outer.width
        && inner.y + inner.height <= outer.y + outer.height
}

fn has_clipped_pending_shader(
    pending: &[ResolvedComposite],
    z: usize,
    mut clipped_by: impl FnMut(DeviceRect, DeviceRect) -> bool,
) -> bool {
    pending.iter().any(|composite| {
        if composite.z_index >= z || !matches!(composite.kind, ResolvedCompositeKind::Shader { .. })
        {
            return false;
        }
        let Some(coverage) = composite_coverage(composite) else {
            return false;
        };
        let dest = DeviceRect::from_tuple(composite.dest);
        clipped_by(coverage, dest)
    })
}

pub(super) fn stage_needs_page_flush(
    pass: &LayerPass<'_>,
    items: &[PendingBackdrop<'_>],
    plan: &StagePlanScratch,
    stage_end: usize,
) -> bool {
    if pass.page_untouched()
        || stage_has_direct_gradient_blur_atlas(items)
        || has_unflushed_ops_touching(pass, stage_end, |rect| {
            items
                .iter()
                .any(|item| item.capture_rect.intersect(rect).is_some())
        })
        || has_clipped_pending_shader(pass.pending, stage_end, |coverage, dest| {
            items.iter().any(|item| {
                item.capture_rect.intersect(coverage).is_some()
                    && !contains_rect(item.capture_rect, dest)
            })
        })
    {
        return true;
    }
    let page_pixels = u64::from(pass.page.texture.width) * u64::from(pass.page.texture.height);
    let mut capture_pixels = 0_u64;
    for &(w, h) in &plan.layout.atlas_sizes {
        capture_pixels = capture_pixels.saturating_add(u64::from(w) * u64::from(h));
    }
    for (index, item) in items.iter().enumerate() {
        if plan
            .layout
            .placements
            .get(index)
            .copied()
            .flatten()
            .is_none()
        {
            let (w, h) = item.capture_rect.pixel_size();
            capture_pixels = capture_pixels.saturating_add(u64::from(w) * u64::from(h));
        }
    }
    capture_pixels.saturating_mul(2) >= page_pixels
}

pub(super) fn child_needs_page_flush(
    pass: &LayerPass<'_>,
    child: &ChildLayer,
    z: usize,
    budget: SurfaceBudget,
) -> bool {
    if pass.page_untouched() || pass.beneath.page.is_some() || pass.layer.backdrop(child).is_some()
    {
        return true;
    }
    let frame = ChildFrame::of(child, pass.scale, &pass.window());
    if frame.translation.is_none() {
        return true;
    }
    let Some(visible) = frame.visible else {
        return false;
    };
    let shown =
        child_surface_bound(child, frame.snap, pass.scale, &pass.window()).unwrap_or(visible);
    let Some(plan) = SurfacePlan::of((pass.layer, child), pass.scale, frame.grid, shown, budget)
    else {
        return false;
    };
    let Some(child_in_parent) = plan.grid_dest else {
        return true;
    };
    let guard = child_in_parent.expand(2.0);
    if has_unflushed_ops_touching(pass, z + 1, |rect| guard.intersect(rect).is_some()) {
        return true;
    }
    let page_pixels = u64::from(pass.page.texture.width) * u64::from(pass.page.texture.height);
    let (child_w, child_h) = plan.surface_rect.pixel_size();
    let child_pixels = u64::from(child_w) * u64::from(child_h);
    child_pixels.saturating_mul(2) >= page_pixels
}

// How far around a nested layer its glass reads the page: past the widest blur
// and the longest bend of the material.
const NESTED_READ_REACH_DP: f32 = 96.0;

impl<C: FrameCommandRecorder> FrameExecutor<'_, '_, C> {
    // The page that a child at `z` reads through its content, where that is not
    // the page of its layer alone. A layer over a page of its own sees that one
    // too, so both go into one picture. A child that is not just moved by
    // `shift` reads no composite that waits for the page, so they go onto it.
    pub(super) fn page_beneath_child(
        &mut self,
        pass: &mut LayerPass<'_>,
        z: usize,
        shown: DeviceRect,
        shift: Option<Point>,
    ) -> Result<Option<Page>, String> {
        if pass.beneath.page.is_some() {
            let bounds = pass.window().bounds;
            let around = shown.expand(NESTED_READ_REACH_DP * pass.scale);
            let rect = around.intersect(bounds).unwrap_or(bounds).snap_out();
            let texture = self.capture(pass, z + 1, rect, "Page Beneath a Nested Layer")?;
            return Ok(Some(Page {
                texture,
                offset: [rect.x, rect.y],
                window: None,
            }));
        }
        if shift.is_none() && pass.pending.iter().any(|composite| composite.z_index <= z) {
            self.flush_page(pass, z + 1)?;
        }
        ensure_sorted_by_key(pass.pending, composite_z);
        Ok(None)
    }
}

// What the child reads beneath it: the page of its layer with all that the
// layer draws up to `z`, or the one picture of both that `beneath_all` holds.
pub(super) fn beneath_for_child<'a>(
    (scene, own_page, scale, own_base): (SceneView<'a>, &Page, f32, wgpu::LoadOp<wgpu::Color>),
    (drawn_all, own_pending): (&'a [ResolvedComposite], &'a [ResolvedComposite]),
    (child, beneath_all): (&ChildLayer, Option<&Page>),
    z: usize,
    shift: Option<Point>,
) -> Result<Beneath<'a>, String> {
    let (page, base, pending_all) = match beneath_all {
        Some(page) => (page, wgpu::LoadOp::Load, &[][..]),
        None => (own_page, own_base, own_pending),
    };
    let source = Rc::clone(&page.texture);
    let origin = page.offset;
    let placement = match shift {
        Some(shift) => PagePlacement::Translated {
            shift: [shift.x, shift.y],
        },
        None => surface_sources::projected_placement((page.window().bounds, origin), child, scale)?,
    };
    let page = Some(PageBase {
        source,
        origin,
        placement,
    });
    let shift = shift.unwrap_or_default();
    let drawn = &drawn_all[..drawn_all.partition_point(|composite| composite.z_index <= z)];
    let pending = &pending_all[..pending_all.partition_point(|composite| composite.z_index <= z)];
    let source = Some(BeneathSegment {
        base,
        scene,
        z_end: z + 1,
        drawn,
        pending,
        placement: [-shift.x, -shift.y],
    });
    Ok(Beneath {
        base: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
        page,
        source,
    })
}

#[derive(Clone, Copy)]
pub(super) struct CaptureOwn {
    pub(super) offset: [f32; 2],
    pub(super) own_end: usize,
    pub(super) scissor: (u32, u32, u32, u32),
    // The colour of the clear that the page still waits for, which the
    // capture's first op draws in place of its own.
    page_fill: Option<[f32; 4]>,
}

#[derive(Default)]
pub(super) struct CaptureScratch {
    pub(super) fixups: Vec<OpsSpan>,
    pub(super) own: Vec<Option<CaptureOwn>>,
    pub(super) segments: PassSegmentScratch,
}

impl CaptureScratch {
    pub(super) fn clear(&mut self) {
        self.fixups.clear();
        self.own.clear();
        self.segments.clear();
    }

    pub(super) fn prepare(
        &mut self,
        pass: &LayerPass<'_>,
        regions: &[CaptureRegion],
        target: PassTarget<'_>,
        layer_index: LayerIndex,
    ) -> bool {
        let mut fixes_up = false;
        for region in regions {
            let fixup = push_pending_draw_ops(
                pass.layer.draw_ops(),
                (pass.drawn_z, region.z),
                pass.excluded,
                pass.deferred,
                &mut self.segments.ops,
            );
            let own = pass.window().cut(region.rect).map(|own| {
                let offset = region_offset(region);
                let own_end = pass.pending.partition_point(|c| c.z_index < region.z);
                let scissor = (
                    (own.x - offset[0]) as u32,
                    (own.y - offset[1]) as u32,
                    own.width as u32,
                    own.height as u32,
                );
                let mut own = CaptureOwn {
                    offset,
                    own_end,
                    scissor,
                    page_fill: None,
                };
                let spec = own_segment_spec(layer_index, fixup, own, pass.scale);
                let seg = spec.resolve(
                    pass.layer,
                    pass.deferred,
                    pass.pending,
                    &self.segments.ops,
                    &[],
                );
                fixes_up |= segment_draws_anything(target, &seg);
                own.page_fill = awaited_page_fill(pass, seg.ops, seg.composites);
                own
            });
            self.fixups.push(fixup);
            self.own.push(own);
        }
        fixes_up
    }

    pub(super) fn build_segments(
        &mut self,
        pass: &LayerPass<'_>,
        regions: &[CaptureRegion],
        layer_index: LayerIndex,
    ) {
        let page_untouched = pass.page_untouched();
        let clear_transparent = matches!(
            shaded_backdrop::capture_clear_op(pass),
            wgpu::LoadOp::Clear(color) if color == wgpu::Color::TRANSPARENT
        );
        for ((region, &fixup), &own) in regions.iter().zip(&self.fixups).zip(&self.own) {
            let base_start = self.segments.composites.len();
            if let Some(base) = pass
                .beneath
                .page
                .as_ref()
                .and_then(|b| b.under(region.rect))
            {
                self.segments.composites.push(base);
            }
            if !page_untouched && let Some(blit) = pass.page.blit(region.rect) {
                self.segments.composites.push(blit);
            }
            // The first unmasked blit into a freshly cleared transparent region
            // is identical under `Src` and avoids blending over fast-cleared tiles.
            if clear_transparent
                && let Some(first) = self.segments.composites.get_mut(base_start)
                && let ResolvedCompositeKind::Blit {
                    blend_mode: mode @ BlendMode::SrcOver,
                    rounded_mask: None,
                    ..
                } = &mut first.kind
            {
                *mode = BlendMode::Src;
            }
            let base_end = self.segments.composites.len();
            let (region_width, region_height) = region.rect.pixel_size();
            let region_scissor = (
                region.origin[0] as u32,
                region.origin[1] as u32,
                region_width,
                region_height,
            );
            self.segments.specs.push(PassSegmentSpec {
                scene: None,
                ops: OpsSpan::Empty,
                composites: CompositesSpan::Scratch(base_start, base_end),
                offset: region_offset(region),
                scissor: Some(region_scissor),
                first_run_window: None,
                transform: SegmentTransform::Identity,
                scale: pass.scale,
            });
            push_translated_beneath_pending(&mut self.segments, pass, region, region_scissor);
            if let Some(own) = own {
                self.segments
                    .specs
                    .push(own_segment_spec(layer_index, fixup, own, pass.scale));
            }
        }
    }
}

fn push_translated_beneath_pending(
    segments: &mut PassSegmentScratch,
    pass: &LayerPass<'_>,
    region: &CaptureRegion,
    region_scissor: (u32, u32, u32, u32),
) {
    let (
        Some(PageBase {
            placement: PagePlacement::Translated { shift },
            ..
        }),
        Some(segment),
    ) = (&pass.beneath.page, &pass.beneath.source)
    else {
        return;
    };
    if segment.pending.is_empty() {
        return;
    }
    let parent_region = region.rect.translated(Point::new(shift[0], shift[1]));
    let pending_start = segments.composites.len();
    segments.composites.extend(
        segment
            .pending
            .iter()
            .filter(|composite| {
                composite_coverage(composite)
                    .is_some_and(|cov| cov.intersect(parent_region).is_some())
            })
            .cloned(),
    );
    let pending_end = segments.composites.len();
    if pending_end > pending_start {
        let offset = region_offset(region);
        segments.specs.push(PassSegmentSpec {
            scene: None,
            ops: OpsSpan::Empty,
            composites: CompositesSpan::Scratch(pending_start, pending_end),
            offset: [offset[0] + shift[0], offset[1] + shift[1]],
            scissor: Some(region_scissor),
            first_run_window: None,
            transform: SegmentTransform::Identity,
            scale: pass.scale,
        });
    }
}

fn own_segment_spec(
    layer_index: LayerIndex,
    ops: OpsSpan,
    own: CaptureOwn,
    scale: f32,
) -> PassSegmentSpec {
    PassSegmentSpec {
        scene: Some(layer_index),
        ops,
        composites: CompositesSpan::Pending(0, own.own_end),
        offset: own.offset,
        scissor: Some(own.scissor),
        first_run_window: own.page_fill.map(FirstRun::SnappedPageFill),
        transform: SegmentTransform::Identity,
        scale,
    }
}

pub(super) fn push_z_ordered_ops(ops: &[DrawOp], scratch: &mut Vec<DrawOp>) -> OpsSpan {
    let end = ops.partition_point(|op| op.z_index() < usize::MAX);
    let range = &ops[..end];
    if range.is_empty() {
        return OpsSpan::Empty;
    }
    if range.is_sorted_by_key(draw_op_z) {
        return OpsSpan::Layer(0, end);
    }
    let start = scratch.len();
    scratch.extend_from_slice(range);
    ensure_sorted_by_key(&mut scratch[start..], draw_op_z);
    OpsSpan::Scratch(start, scratch.len())
}

pub(super) fn push_pending_draw_ops(
    scene_ops: &[DrawOp],
    (drawn_z, z): (usize, usize),
    excluded: &[(usize, usize)],
    deferred: &[DrawOp],
    scratch: &mut Vec<DrawOp>,
) -> OpsSpan {
    let (base_start, base_end) = if z <= drawn_z {
        (0, 0)
    } else {
        (
            scene_ops.partition_point(|op| op.z_index() < drawn_z),
            scene_ops.partition_point(|op| op.z_index() < z),
        )
    };
    let deferred_end = deferred.partition_point(|op| op.z_index() < z);
    if base_start == base_end {
        return if deferred_end == 0 {
            OpsSpan::Empty
        } else {
            OpsSpan::Deferred(0, deferred_end)
        };
    }
    if excluded.is_empty() && deferred_end == 0 {
        return OpsSpan::Layer(base_start, base_end);
    }
    let out_start = scratch.len();
    if excluded.is_empty() {
        scratch.extend_from_slice(&scene_ops[base_start..base_end]);
    } else {
        scratch.extend(
            scene_ops[base_start..base_end]
                .iter()
                .copied()
                .filter(|op| {
                    !excluded
                        .iter()
                        .any(|(from, to)| op.z_index() >= *from && op.z_index() < *to)
                }),
        );
    }
    if scratch.len() == out_start {
        return if deferred_end == 0 {
            OpsSpan::Empty
        } else {
            OpsSpan::Deferred(0, deferred_end)
        };
    }
    if deferred_end > 0 {
        scratch.extend_from_slice(&deferred[..deferred_end]);
        ensure_sorted_by_key(&mut scratch[out_start..], draw_op_z);
    }
    OpsSpan::Scratch(out_start, scratch.len())
}
