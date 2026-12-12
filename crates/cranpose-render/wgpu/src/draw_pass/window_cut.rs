use std::ops::Range;

use cranpose_ui_graphics::Rect;

use super::{PassSegment, PassTarget, op_draw_bounds, segment_viewport_rect};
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
// part, the run of the cut's ops, and whether that run starts with the
// segment's first op.
struct Cut {
    source: usize,
    scissor: (u32, u32, u32, u32),
    ops: Range<usize>,
    first: bool,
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
                    let item = op_draw_bounds(segment.scene, op, segment.scale)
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
                .map(|op| op_draw_bounds(segment.scene, op, segment.scale)),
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

    // Cuts `segments` to each of `parts` in turn, in their order: each
    // segment's part in the first, then in the next. The parts share no
    // pixel, so no pixel draws twice. A single part only narrows each
    // segment's scissor: the pass tests each op against it once anyway.
    // Out of line: only a page drawn through a damage window runs it.
    #[inline(never)]
    pub(crate) fn cut<'a>(
        &'a mut self,
        segments: &mut Vec<PassSegment<'a>>,
        parts: &[(u32, u32, u32, u32)],
        target: PassTarget<'_>,
    ) {
        if let &[only] = parts {
            segments.retain_mut(
                |segment| match intersect_scissors(segment.scissor, Some(only)) {
                    Some(scissor) => {
                        segment.scissor = scissor;
                        true
                    }
                    None => false,
                },
            );
            return;
        }
        self.ops.clear();
        self.cuts.clear();
        for (source, segment) in segments.iter().enumerate() {
            self.fill_segment_bounds(segment);
            for &part in parts {
                let Some(Some(scissor)) = intersect_scissors(segment.scissor, Some(part)) else {
                    continue;
                };
                let cut = PassSegment {
                    scissor: Some(scissor),
                    ..segment.clone()
                };
                let start = self.ops.len();
                let first = self.append_part_ops(segment, segment_viewport_rect(target, &cut));
                self.cuts.push(Cut {
                    source,
                    scissor,
                    ops: start..self.ops.len(),
                    first,
                });
            }
        }
        let this: &'a Self = self;
        let sources = segments.len();
        for cut in this.cuts.iter() {
            let segment = segments[cut.source].clone();
            segments.push(PassSegment {
                ops: &this.ops[cut.ops.clone()],
                scissor: Some(cut.scissor),
                first_run_window: segment.first_run_window.filter(|_| cut.first),
                ..segment
            });
        }
        segments.drain(..sources);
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

    pub(crate) fn prepend_fills<'a>(
        &self,
        segments: &mut Vec<PassSegment<'a>>,
        base: &PassSegment<'a>,
    ) {
        let slice = self.as_slice();
        segments.reserve(slice.len());
        for &scissor in slice {
            segments.push(PassSegment {
                scissor: Some(scissor),
                ..base.clone()
            });
        }
        segments.rotate_right(slice.len());
    }
}
