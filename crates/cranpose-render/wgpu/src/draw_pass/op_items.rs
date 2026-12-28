use cranpose_ui_graphics::Rect;

use super::{
    FirstRun, Item, PassSegment, PassTarget, ResolvedComposite,
    op_bounds::{run_draw_bounds, solid_fill_draw_bounds},
    op_is_visible_in_rect,
    pass_segment::OpsScope,
    target_space::dest_in_target,
};
use crate::{
    ablation::Ablation,
    render::{segment_scene_rect, text_draw_geometry_in_rect, text_logical_geometry_for_draw},
    run_store::run_has_shapes,
    scene::{DrawOp, DrawOpKind, RunDraw, SolidFillDraw, TextDraw},
    scenes::SceneView,
    scissor::{intersect_scissors, scissor_in_target},
};

// Whether ops still need per-op culling against the segment viewport rect,
// or `WindowCut` already kept only ops whose bounds overlap `scissor`.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum OpCulling {
    Whole,
    CutIdentity,
    CutTransformed,
}

impl OpCulling {
    #[inline]
    pub(super) fn of(segment: &PassSegment<'_>) -> Self {
        match segment.ops_scope {
            OpsScope::Whole => Self::Whole,
            OpsScope::CutPlain | OpsScope::CutMixed => {
                if segment.transform.is_identity() {
                    Self::CutIdentity
                } else {
                    Self::CutTransformed
                }
            }
        }
    }

    #[inline]
    pub(super) fn text_geometry(
        self,
        text: &TextDraw,
        viewport_rect: Rect,
        root_scale: f32,
    ) -> Option<(Rect, f32)> {
        match self {
            Self::Whole => text_draw_geometry_in_rect(text, viewport_rect, root_scale),
            Self::CutIdentity | Self::CutTransformed => {
                text_logical_geometry_for_draw(text, root_scale)
            }
        }
    }

    #[inline]
    pub(super) fn run_bounds(
        self,
        run: &RunDraw,
        viewport_rect: Rect,
        root_scale: f32,
    ) -> Option<Rect> {
        match self {
            Self::Whole => visible_run_bounds(run, viewport_rect, root_scale),
            Self::CutIdentity if run.holds_only_rects() => Some(run.bounds),
            Self::CutIdentity | Self::CutTransformed => run_draw_bounds(run, root_scale),
        }
    }

    #[inline]
    pub(super) fn solid_fill_bounds(
        self,
        fill: &SolidFillDraw,
        viewport_rect: Rect,
        root_scale: f32,
    ) -> Option<Rect> {
        match self {
            Self::Whole => visible_solid_fill_bounds(fill, viewport_rect, root_scale),
            Self::CutIdentity => Some(fill.bounds()),
            Self::CutTransformed => solid_fill_draw_bounds(fill, root_scale),
        }
    }

    #[inline]
    pub(super) fn retained_chunk_visible(self, bounds: Rect, viewport_rect: Rect) -> bool {
        match self {
            Self::Whole => bounds.intersect(viewport_rect).is_some(),
            Self::CutIdentity | Self::CutTransformed => true,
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
    pending: OpItems<'a>,
    target_size: (u32, u32),
    offset: [f32; 2],
    scissor: Option<(u32, u32, u32, u32)>,
    first_run_window: Option<FirstRun>,
    texts: Texts,
    culling: OpCulling,
}

impl<'a> PassItems<'a> {
    pub(super) fn single_op(
        scene: SceneView<'a>,
        op: DrawOp,
        window: Option<FirstRun>,
        (viewport_rect, root_scale, texts): (Rect, f32, Texts),
    ) -> Self {
        Self {
            scene,
            ops: &[],
            op_index: 0,
            composites: &[],
            pending: OpItems::of(
                scene,
                op,
                window,
                (viewport_rect, root_scale, texts, OpCulling::Whole),
            ),
            target_size: (0, 0),
            offset: [0.0; 2],
            scissor: None,
            first_run_window: None,
            texts,
            culling: OpCulling::Whole,
        }
    }
}

impl<'a> Iterator for PassItems<'a> {
    type Item = Item<'a>;

    fn next(&mut self) -> Option<Item<'a>> {
        loop {
            if let Some(item) = self.pending.next() {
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
            let window = (self.op_index == 0)
                .then(|| self.first_run_window.take())
                .flatten();
            self.op_index += 1;
            self.pending = OpItems::of(
                self.scene,
                op,
                window,
                (
                    self.pending.viewport_rect,
                    self.pending.root_scale,
                    self.texts,
                    self.culling,
                ),
            );
        }
    }
}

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
        pending: OpItems::empty(viewport_rect, segment.scale),
        target_size,
        offset: segment.offset,
        scissor: segment.scissor,
        first_run_window: segment.first_run_window.clone(),
        texts,
        culling: OpCulling::of(segment),
    }
}

/// What one op draws into a segment's viewport.
enum OpItem<'a> {
    Draw(Item<'a>),
    /// A shadow's texts, drawn next, and its casters when unblurred.
    Shadow(std::slice::Iter<'a, TextDraw>, Option<Item<'a>>),
    Nothing,
}

/// The items one op draws into a segment's viewport, in order: its own, or
/// a shadow's casters and then the shadow's texts that reach the viewport.
pub(super) struct OpItems<'a> {
    first: Option<Item<'a>>,
    texts: std::slice::Iter<'a, TextDraw>,
    viewport_rect: Rect,
    root_scale: f32,
}

impl<'a> OpItems<'a> {
    fn empty(viewport_rect: Rect, root_scale: f32) -> Self {
        Self {
            first: None,
            texts: [].iter(),
            viewport_rect,
            root_scale,
        }
    }

    /// See [`op_item`].
    pub(super) fn of(
        scene: SceneView<'a>,
        op: DrawOp,
        window: Option<FirstRun>,
        (viewport_rect, root_scale, texts, culling): (Rect, f32, Texts, OpCulling),
    ) -> Self {
        let (first, texts) = match op_item(
            scene,
            op,
            window,
            (viewport_rect, root_scale, texts, culling),
        ) {
            OpItem::Draw(item) => (Some(item), [].iter()),
            OpItem::Shadow(texts, casters) => (casters, texts),
            OpItem::Nothing => (None, [].iter()),
        };
        Self {
            first,
            texts,
            viewport_rect,
            root_scale,
        }
    }
}

impl<'a> Iterator for OpItems<'a> {
    type Item = Item<'a>;

    fn next(&mut self) -> Option<Item<'a>> {
        if let Some(item) = self.first.take() {
            return Some(item);
        }
        let (viewport_rect, root_scale) = (self.viewport_rect, self.root_scale);
        self.texts.find_map(|text| {
            text_draw_geometry_in_rect(text, viewport_rect, root_scale)
                .map(|geometry| Item::Text(text, geometry))
        })
    }
}

/// The item `op` draws into `viewport_rect`, its records windowed by
/// `window`; texts are left out when `texts` skips them. A text's and a run's
/// visibility tests work out their geometry and bounds, which their draws
/// take on.
fn op_item(
    scene: SceneView<'_>,
    op: DrawOp,
    window: Option<FirstRun>,
    (viewport_rect, root_scale, texts, culling): (Rect, f32, Texts, OpCulling),
) -> OpItem<'_> {
    let item = match op.kind() {
        DrawOpKind::Text(index) => {
            if texts == Texts::Drawn {
                let text = scene.text(index);
                culling
                    .text_geometry(text, viewport_rect, root_scale)
                    .map(|geometry| Item::Text(text, geometry))
            } else {
                None
            }
        }
        DrawOpKind::Run(index) => {
            let run = scene.run(index);
            if run_has_shapes(run) {
                culling
                    .run_bounds(run, viewport_rect, root_scale)
                    .map(|bounds| Item::Run(super::item::ShapeItem::Run(run), window, bounds))
            } else {
                None
            }
        }
        DrawOpKind::SolidFill(index) => {
            let fill = scene.solid_fill(index);
            culling
                .solid_fill_bounds(fill, viewport_rect, root_scale)
                .map(|bounds| Item::Run(super::item::ShapeItem::Solid(fill), window, bounds))
        }
        _ if culling == OpCulling::Whole
            && !op_is_visible_in_rect(scene, op, viewport_rect, root_scale) =>
        {
            None
        }
        DrawOpKind::Shadow(index) => {
            let shadow = scene.shadow_draw(index);
            let casters = shadow.shapes.as_ref().and_then(|run| {
                visible_run_bounds(run, viewport_rect, root_scale)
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

/// The draw bounds of `run` (see [`run_draw_bounds`]) when it draws into
/// `viewport_rect`.
pub(super) fn visible_run_bounds(
    run: &RunDraw,
    viewport_rect: Rect,
    root_scale: f32,
) -> Option<Rect> {
    run_draw_bounds(run, root_scale).filter(|bounds| bounds.intersect(viewport_rect).is_some())
}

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
