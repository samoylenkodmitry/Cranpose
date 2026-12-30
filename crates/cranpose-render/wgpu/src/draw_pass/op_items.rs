use cranpose_ui_graphics::Rect;

#[cfg(not(any(target_arch = "wasm32", target_os = "zkvm")))]
use super::op_bounds::solid_fill_draw_bounds;
use super::{
    FirstRun, Item, PassSegment, PassTarget, ResolvedComposite,
    op_bounds::{
        boxes_overlap, op_draw_bounds, rect_box, rect_from_array, run_draw_bounds_scaled,
        solid_fill_draw_bounds_scaled, text_draw_geometry_in_box,
    },
    pass_segment::OpsScope,
    target_space::dest_in_target,
};
use crate::{
    ablation::Ablation,
    geometry::SnapScale,
    render::segment_scene_rect,
    run_store::run_has_shapes,
    scene::{DrawOp, DrawOpKind, RunDraw, SolidFillDraw, TextDraw},
    scenes::SceneView,
    scissor::{intersect_scissors, scissor_in_target},
};

// Whether ops still need per-op culling against the segment viewport rect,
// or `WindowCut` already kept only ops whose bounds overlap `scissor` and
// stored their snapped item rects in parallel.
#[derive(Clone, Copy)]
pub(super) enum OpCulling<'a> {
    Whole,
    Cut(&'a [[f32; 4]]),
}

impl<'a> OpCulling<'a> {
    #[inline]
    pub(super) fn of(segment: &PassSegment<'a>) -> Self {
        match segment.ops_scope {
            OpsScope::Whole => Self::Whole,
            OpsScope::CutPlain(rects) | OpsScope::CutMixed(rects) => Self::Cut(rects),
        }
    }

    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    pub(super) fn text_geometry(
        self,
        text: &TextDraw,
        op_index: usize,
        viewport_box: [f32; 4],
        snap: SnapScale,
    ) -> Option<(Rect, f32)> {
        match self {
            Self::Whole => text_draw_geometry_in_box(text, viewport_box, snap),
            Self::Cut(rects) => {
                let rect = rects.get(op_index).copied()?;
                let root_scale = snap.raw();
                let text_scale = if text.is_plain_extra() {
                    root_scale
                } else {
                    text.scale() * root_scale
                };
                Some((rect_from_array(rect), text_scale))
            }
        }
    }

    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    pub(super) fn run_bounds(
        self,
        run: &RunDraw,
        op_index: usize,
        viewport_box: [f32; 4],
        snap: SnapScale,
    ) -> Option<Rect> {
        match self {
            Self::Whole => run_draw_bounds_scaled(run, snap)
                .filter(|&bounds| boxes_overlap(rect_box(bounds), viewport_box)),
            Self::Cut(rects) => rects.get(op_index).copied().map(rect_from_array),
        }
    }

    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    pub(super) fn solid_fill_bounds(
        self,
        fill: &SolidFillDraw,
        op_index: usize,
        viewport_box: [f32; 4],
        snap: SnapScale,
    ) -> Option<Rect> {
        match self {
            Self::Whole => solid_fill_draw_bounds_scaled(fill, snap)
                .filter(|&bounds| boxes_overlap(rect_box(bounds), viewport_box)),
            Self::Cut(rects) => rects.get(op_index).copied().map(rect_from_array),
        }
    }

    #[inline]
    pub(super) fn retained_chunk_visible(self, bounds: Rect, viewport_box: [f32; 4]) -> bool {
        match self {
            Self::Whole => boxes_overlap(rect_box(bounds), viewport_box),
            Self::Cut(_) => true,
        }
    }
}

// Whether a segment's texts draw, or the text ablation leaves them out.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Texts {
    Drawn,
    Skipped,
}

impl Texts {
    pub(super) fn under(ablation: &Ablation) -> Self {
        if ablation.text {
            Self::Skipped
        } else {
            Self::Drawn
        }
    }
}

// Concrete item stream shared by full segments and single-op atlas members so
// `PassPrep::items` and its helpers compile once instead of per iterator type.
pub(super) struct PassItems<'a> {
    scene: SceneView<'a>,
    ops: &'a [DrawOp],
    op_index: usize,
    composites: &'a [ResolvedComposite],
    shadow_texts: std::slice::Iter<'a, TextDraw>,
    viewport_box: [f32; 4],
    snap: SnapScale,
    target_size: (u32, u32),
    offset: [f32; 2],
    scissor: Option<(u32, u32, u32, u32)>,
    first_run_window: Option<FirstRun>,
    texts: Texts,
    culling: OpCulling<'a>,
}

impl<'a> PassItems<'a> {
    pub(super) fn single_op(
        scene: SceneView<'a>,
        op: &'a DrawOp,
        window: Option<FirstRun>,
        (viewport_rect, root_scale, texts): (Rect, f32, Texts),
    ) -> Self {
        Self {
            scene,
            ops: std::slice::from_ref(op),
            op_index: 0,
            composites: &[],
            shadow_texts: [].iter(),
            viewport_box: rect_box(viewport_rect),
            snap: SnapScale::of(root_scale),
            target_size: (0, 0),
            offset: [0.0; 2],
            scissor: None,
            first_run_window: window,
            texts,
            culling: OpCulling::Whole,
        }
    }
}

#[cold]
#[inline(never)]
fn next_shadow_text<'a>(
    texts: &mut std::slice::Iter<'a, TextDraw>,
    viewport_box: [f32; 4],
    snap: SnapScale,
) -> Option<Item<'a>> {
    texts.find_map(|text| {
        text_draw_geometry_in_box(text, viewport_box, snap)
            .map(|geometry| Item::Text(text, geometry))
    })
}

impl<'a> Iterator for PassItems<'a> {
    type Item = Item<'a>;

    fn next(&mut self) -> Option<Item<'a>> {
        loop {
            if !self.shadow_texts.as_slice().is_empty()
                && let Some(item) =
                    next_shadow_text(&mut self.shadow_texts, self.viewport_box, self.snap)
            {
                return Some(item);
            }
            let next_op = self.ops.get(self.op_index);
            if let Some((composite, rest)) = self.composites.split_first()
                && next_op.is_none_or(|op| composite.z_index <= op.z_index())
            {
                self.composites = rest;
                if composite_visible(composite, self.target_size, self.offset, self.scissor) {
                    return Some(Item::Composite(composite));
                }
                continue;
            }
            let op = *next_op?;
            let op_index = self.op_index;
            let window = (op_index == 0)
                .then(|| self.first_run_window.take())
                .flatten();
            self.op_index = op_index + 1;
            match op_item(
                self.scene,
                (op, op_index, window),
                (self.viewport_box, self.snap, self.texts, self.culling),
            ) {
                OpItem::Draw(item) => return Some(item),
                OpItem::Shadow(texts, casters) => {
                    self.shadow_texts = texts;
                    if let Some(item) = casters {
                        return Some(item);
                    }
                }
                OpItem::Nothing => {}
            }
        }
    }
}

#[cfg_attr(target_arch = "wasm32", inline(never))]
pub(super) fn merge_items<'a>(
    segment: &PassSegment<'a>,
    viewport_rect: Rect,
    target_size: (u32, u32),
    texts: Texts,
) -> PassItems<'a> {
    PassItems {
        scene: segment.scene,
        ops: segment.ops,
        op_index: 0,
        composites: segment.composites,
        shadow_texts: [].iter(),
        viewport_box: rect_box(viewport_rect),
        snap: SnapScale::of(segment.scale),
        target_size,
        offset: segment.offset,
        scissor: segment.scissor,
        first_run_window: segment.first_run_window.clone(),
        texts,
        culling: OpCulling::of(segment),
    }
}

// What one op draws into a segment's viewport.
enum OpItem<'a> {
    Draw(Item<'a>),
    // A shadow's texts, drawn next, and its casters when unblurred.
    Shadow(std::slice::Iter<'a, TextDraw>, Option<Item<'a>>),
    Nothing,
}

// The item `op` draws into `viewport_box`, its records windowed by `window`;
// texts are left out when `texts` skips them. A text's and a run's visibility
// tests work out their geometry and bounds, which their draws take on.
#[cfg_attr(not(target_arch = "wasm32"), inline)]
fn op_item<'a>(
    scene: SceneView<'a>,
    (op, op_index, window): (DrawOp, usize, Option<FirstRun>),
    (viewport_box, snap, texts, culling): ([f32; 4], SnapScale, Texts, OpCulling<'a>),
) -> OpItem<'a> {
    let item = match op.kind() {
        DrawOpKind::Text(index) => {
            if texts == Texts::Drawn {
                let text = scene.text(index);
                culling
                    .text_geometry(text, op_index, viewport_box, snap)
                    .map(|geometry| Item::Text(text, geometry))
            } else {
                None
            }
        }
        DrawOpKind::Run(index) => {
            let run = scene.run(index);
            if run_has_shapes(run) {
                culling
                    .run_bounds(run, op_index, viewport_box, snap)
                    .map(|bounds| Item::Run(super::item::ShapeItem::Run(run), window, bounds))
            } else {
                None
            }
        }
        DrawOpKind::SolidFill(index) => {
            let fill = scene.solid_fill(index);
            culling
                .solid_fill_bounds(fill, op_index, viewport_box, snap)
                .map(|bounds| Item::Run(super::item::ShapeItem::Solid(fill), window, bounds))
        }
        _ if matches!(culling, OpCulling::Whole)
            && !op_draw_bounds(scene, op, snap.raw())
                .is_some_and(|bounds| boxes_overlap(rect_box(bounds), viewport_box)) =>
        {
            None
        }
        DrawOpKind::Shadow(index) => {
            let shadow = scene.shadow_draw(index);
            let casters = shadow.shapes.as_ref().and_then(|run| {
                run_draw_bounds_scaled(run, snap)
                    .filter(|&bounds| boxes_overlap(rect_box(bounds), viewport_box))
                    .map(|bounds| Item::Run(super::item::ShapeItem::Run(run), None, bounds))
            });
            return OpItem::Shadow(shadow.texts.iter(), casters);
        }
        DrawOpKind::Image(index) => Some(Item::Image(index)),
        DrawOpKind::RRectShadow(index) => Some(Item::RRectShadow(scene.rrect_shadow(index))),
        DrawOpKind::RetainedChunk(index) => Some(Item::RetainedChunk(scene.retained_chunk(index))),
    };
    item.map_or(OpItem::Nothing, OpItem::Draw)
}

#[cfg(not(any(target_arch = "wasm32", target_os = "zkvm")))]
pub(super) fn visible_solid_fill_bounds(
    fill: &SolidFillDraw,
    viewport_rect: Rect,
    root_scale: f32,
) -> Option<Rect> {
    solid_fill_draw_bounds(fill, root_scale)
        .filter(|bounds| bounds.intersect(viewport_rect).is_some())
}

pub(super) fn composite_visible(
    composite: &ResolvedComposite,
    target_size: (u32, u32),
    segment_offset: [f32; 2],
    segment_scissor: Option<(u32, u32, u32, u32)>,
) -> bool {
    let (x, y, width, height) = dest_in_target(composite.dest, segment_offset);
    let (left, top, right, bottom) = match segment_scissor {
        Some((sx, sy, sw, sh)) => (sx as f32, sy as f32, (sx + sw) as f32, (sy + sh) as f32),
        None => (0.0, 0.0, target_size.0 as f32, target_size.1 as f32),
    };
    if x >= right || y >= bottom || x + width <= left || y + height <= top {
        return false;
    }
    composite.scissor.is_none_or(|scissor| {
        let own = scissor_in_target(scissor, target_size, segment_offset);
        own.is_some() && intersect_scissors(own, segment_scissor).is_some()
    })
}

// The logical rect a segment's draws are judged against under `scissor`
// (or the whole target when `None`), at the segment's offset, mapped back
// through the segment's transform.
pub(super) fn segment_viewport_rect_for_scissor(
    target: PassTarget<'_>,
    segment: &PassSegment<'_>,
    scissor: Option<(u32, u32, u32, u32)>,
) -> Rect {
    let (x, y, width, height) = scissor.unwrap_or((0, 0, target.width, target.height));
    segment_scene_rect(
        segment.transform,
        Rect {
            x: segment.offset[0] + x as f32,
            y: segment.offset[1] + y as f32,
            width: width as f32,
            height: height as f32,
        },
        segment.scale,
    )
}

// The logical rect a segment's draws are judged against: its scissor
// within the target, or the whole target, at the segment's offset, mapped
// back through the segment's transform.
pub(super) fn segment_viewport_rect(target: PassTarget<'_>, segment: &PassSegment<'_>) -> Rect {
    segment_viewport_rect_for_scissor(target, segment, segment.scissor)
}

/// Whether drawing `segment` into `target` touches any pixel: some op or
/// composite of it reaches into its scissor, by the same test the pass
/// applies when it draws.
pub(crate) fn segment_draws_anything(target: PassTarget<'_>, segment: &PassSegment<'_>) -> bool {
    let viewport_rect = segment_viewport_rect(target, segment);
    merge_items(
        segment,
        viewport_rect,
        (target.width, target.height),
        Texts::Drawn,
    )
    .next()
    .is_some()
}
