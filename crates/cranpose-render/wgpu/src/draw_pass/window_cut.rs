use std::ops::Range;

use cranpose_ui_graphics::Rect;

use super::{
    PassSegment, PassTarget, op_draw_bounds,
    op_items::{composite_visible, segment_viewport_rect_for_scissor},
    pass_segment::OpsScope,
};
use crate::{idle_pool::FrameScratch, scene::DrawOp, scissor::intersect_scissors};

#[cfg(not(target_arch = "wasm32"))]
const CHUNK_OPS: usize = 32;
#[cfg(not(target_arch = "wasm32"))]
const EMPTY_BOX: [f32; 4] = [
    f32::INFINITY,
    f32::INFINITY,
    f32::NEG_INFINITY,
    f32::NEG_INFINITY,
];

#[cfg(not(target_arch = "wasm32"))]
#[inline]
fn rect_box(rect: Rect) -> [f32; 4] {
    let x1 = rect.x + rect.width;
    let y1 = rect.y + rect.height;
    if x1 > rect.x && y1 > rect.y {
        [rect.x, rect.y, x1, y1]
    } else {
        EMPTY_BOX
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[inline]
fn boxes_overlap(a: [f32; 4], b: [f32; 4]) -> bool {
    a[0] < b[2] && a[2] > b[0] && a[1] < b[3] && a[3] > b[1]
}

// The segments of a pass into a page drawn in several parts: each segment
// cut to each part, with the ops that reach into that part. A pass works
// out each op's bounds once and groups them into chunk bounds so a part
// skips untouched spans. The lists live across frames.
#[derive(Default)]
pub(crate) struct WindowCut {
    ops: FrameScratch<DrawOp>,
    #[cfg(not(target_arch = "wasm32"))]
    bounds: FrameScratch<[f32; 4]>,
    #[cfg(not(target_arch = "wasm32"))]
    chunks: FrameScratch<[f32; 4]>,
    #[cfg(target_arch = "wasm32")]
    bounds: FrameScratch<Option<Rect>>,
    cuts: FrameScratch<Cut>,
}

// A segment cut to one part: the segment it came from, the scissor of the
// part, the run of the cut's ops, whether that run starts with the segment's
// first op, whether any kept op is an image or shadow, and whether any
// composite overlaps the part.
struct Cut {
    source: usize,
    scissor: (u32, u32, u32, u32),
    ops: Range<usize>,
    first: bool,
    scope: OpsScope,
    has_composites: bool,
}

impl WindowCut {
    pub(crate) fn end_frame(&mut self) {
        self.ops.end_frame();
        self.bounds.end_frame();
        #[cfg(not(target_arch = "wasm32"))]
        self.chunks.end_frame();
        self.cuts.end_frame();
    }

    #[cfg_attr(target_arch = "wasm32", inline(always))]
    fn fill_segment_bounds(&mut self, segment: &PassSegment<'_>) {
        self.bounds.clear();
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.chunks.clear();
            self.bounds.reserve(segment.ops.len());
            self.chunks.reserve(segment.ops.len().div_ceil(CHUNK_OPS));
            for chunk in segment.ops.chunks(CHUNK_OPS) {
                let mut union = EMPTY_BOX;
                for op in chunk {
                    let item = op_draw_bounds(segment.scene, *op, segment.scale)
                        .map_or(EMPTY_BOX, rect_box);
                    union = [
                        union[0].min(item[0]),
                        union[1].min(item[1]),
                        union[2].max(item[2]),
                        union[3].max(item[3]),
                    ];
                    self.bounds.push(item);
                }
                self.chunks.push(union);
            }
        }
        #[cfg(target_arch = "wasm32")]
        self.bounds.extend(
            segment
                .ops
                .iter()
                .map(|op| op_draw_bounds(segment.scene, *op, segment.scale)),
        );
    }

    #[cfg_attr(target_arch = "wasm32", inline(always))]
    fn append_part_ops(&mut self, segment: &PassSegment<'_>, rect: Rect) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let rect = rect_box(rect);
            for ((&union, ops_chunk), bounds_chunk) in self
                .chunks
                .iter()
                .zip(segment.ops.chunks(CHUNK_OPS))
                .zip(self.bounds.chunks(CHUNK_OPS))
            {
                if !boxes_overlap(union, rect) {
                    continue;
                }
                for (&op, &item) in ops_chunk.iter().zip(bounds_chunk) {
                    if boxes_overlap(item, rect) {
                        self.ops.push(op);
                    }
                }
            }
            self.bounds
                .first()
                .is_some_and(|&item| boxes_overlap(item, rect))
        }
        #[cfg(target_arch = "wasm32")]
        {
            let meets = |bounds: &Option<Rect>| {
                bounds.is_some_and(|bounds| bounds.intersect(rect).is_some())
            };
            for (op, bounds) in segment.ops.iter().zip(self.bounds.iter()) {
                if meets(bounds) {
                    self.ops.push(*op);
                }
            }
            self.bounds.first().is_some_and(meets)
        }
    }

    // Cuts `segments` to each of `parts` in turn, in their order, prepending
    // one `fill_base` per part when present. Writing into a pre-sized output
    // avoids growing `segments`, draining the source prefix, and rotating fills.
    // Out of line: a page drawn whole is not cut.
    #[inline(never)]
    pub(crate) fn cut_with_fills<'a>(
        &'a mut self,
        segments: &mut smallvec::SmallVec<[PassSegment<'a>; 4]>,
        parts: &[(u32, u32, u32, u32)],
        target: PassTarget<'_>,
        fill_base: Option<&PassSegment<'a>>,
    ) {
        let target_size = (target.width, target.height);
        if let &[only] = parts {
            cut_single_part(segments, only, target_size, fill_base);
            return;
        }
        self.ops.clear();
        self.cuts.clear();
        for (source, segment) in segments.iter().enumerate() {
            self.fill_segment_bounds(segment);
            let scene_kind = SceneKind::of(segment.scene);
            for &part in parts {
                let Some(Some(scissor)) = intersect_scissors(segment.scissor, Some(part)) else {
                    continue;
                };
                let start = self.ops.len();
                let first = self.append_part_ops(
                    segment,
                    segment_viewport_rect_for_scissor(target, segment, Some(scissor)),
                );
                let has_composites = has_visible_composites(segment, target_size, Some(scissor));
                if start == self.ops.len() && !has_composites {
                    continue;
                }
                self.cuts.push(Cut {
                    source,
                    scissor,
                    ops: start..self.ops.len(),
                    first,
                    scope: scene_kind.cut_scope(&self.ops[start..]),
                    has_composites,
                });
            }
        }
        let this: &'a Self = self;
        let fill_count = if fill_base.is_some() { parts.len() } else { 0 };
        let mut out = smallvec::SmallVec::with_capacity(fill_count + this.cuts.len());
        if let Some(base) = fill_base {
            for &scissor in parts {
                out.push(PassSegment {
                    scissor: Some(scissor),
                    ..base.clone()
                });
            }
        }
        for cut in this.cuts.iter() {
            let segment = &segments[cut.source];
            out.push(PassSegment {
                ops: &this.ops[cut.ops.clone()],
                composites: if cut.has_composites {
                    segment.composites
                } else {
                    &[]
                },
                scissor: Some(cut.scissor),
                first_run_window: segment.first_run_window.clone().filter(|_| cut.first),
                ops_scope: cut.scope,
                ..segment.clone()
            });
        }
        *segments = out;
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SceneKind {
    Plain,
    Mixed,
}

impl SceneKind {
    fn of(scene: crate::scenes::SceneView<'_>) -> Self {
        if scene.images().is_empty()
            && scene.shadow_draws().is_empty()
            && scene.rrect_shadows().is_empty()
        {
            Self::Plain
        } else {
            Self::Mixed
        }
    }

    fn cut_scope(self, ops: &[DrawOp]) -> OpsScope {
        match self {
            Self::Plain => OpsScope::CutPlain,
            Self::Mixed if ops.iter().any(|op| op.kind().is_image_or_shadow()) => {
                OpsScope::CutMixed
            }
            Self::Mixed => OpsScope::CutPlain,
        }
    }
}

fn has_visible_composites(
    segment: &PassSegment<'_>,
    target_size: (u32, u32),
    scissor: Option<(u32, u32, u32, u32)>,
) -> bool {
    segment
        .composites
        .iter()
        .any(|composite| composite_visible(composite, target_size, segment.offset, scissor))
}

fn cut_single_part<'a>(
    segments: &mut smallvec::SmallVec<[PassSegment<'a>; 4]>,
    only: (u32, u32, u32, u32),
    target_size: (u32, u32),
    fill_base: Option<&PassSegment<'a>>,
) {
    segments.retain_mut(
        |segment| match intersect_scissors(segment.scissor, Some(only)) {
            Some(scissor) => {
                segment.scissor = scissor;
                if !has_visible_composites(segment, target_size, scissor) {
                    segment.composites = &[];
                }
                !segment.ops.is_empty() || !segment.composites.is_empty()
            }
            None => false,
        },
    );
    if let Some(base) = fill_base {
        segments.insert(
            0,
            PassSegment {
                scissor: Some(only),
                ..base.clone()
            },
        );
    }
}

pub(crate) struct WindowScissors {
    rects: [(u32, u32, u32, u32); crate::frame::MAX_DAMAGE_RECTS],
    len: usize,
}

impl WindowScissors {
    pub(crate) fn collect(
        parts: &[crate::frame::DeviceRect],
        size: (u32, u32),
        offset: [f32; 2],
    ) -> Self {
        let mut out = Self {
            rects: [(0, 0, 0, 0); crate::frame::MAX_DAMAGE_RECTS],
            len: 0,
        };
        for part in parts {
            if let Some(scissor) = crate::scissor::scissor_in_target(
                (part.x, part.y, part.width, part.height),
                size,
                offset,
            ) && let Some(slot) = out.rects.get_mut(out.len)
            {
                *slot = scissor;
                out.len += 1;
            }
        }
        out
    }

    pub(crate) fn as_slice(&self) -> &[(u32, u32, u32, u32)] {
        &self.rects[..self.len]
    }

    pub(crate) fn fill_stack<'a>(
        &self,
        base: &PassSegment<'a>,
    ) -> smallvec::SmallVec<[PassSegment<'a>; crate::frame::MAX_DAMAGE_RECTS]> {
        let mut out = smallvec::SmallVec::new();
        for &scissor in self.as_slice() {
            out.push(PassSegment {
                scissor: Some(scissor),
                ..base.clone()
            });
        }
        out
    }
}
