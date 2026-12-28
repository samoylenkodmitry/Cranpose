use std::ops::Range;

use cranpose_ui_graphics::whole;

use super::ResolvedComposite;
use crate::{
    geometry::SegmentTransform,
    idle_pool::FrameScratch,
    scene::DrawOp,
    scenes::{LayerIndex, SceneView},
};

/// How a segment's first run is restricted: a record window after a clear or
/// prefix replaced record 0, or a partial-damage page fill whose record 0
/// takes the clear's exact 8-bit colour so damaged and cleared pixels match.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum FirstRun {
    Window(Range<u32>),
    SnappedPageFill([f32; 4]),
}

impl FirstRun {
    pub(super) fn split(first: Option<Self>) -> (Option<[f32; 4]>, Range<u32>) {
        match first {
            Some(Self::SnappedPageFill(color)) => (Some(color), 1..u32::MAX),
            Some(Self::Window(window)) => (None, window),
            None => (None, 0..u32::MAX),
        }
    }

    pub(crate) fn drawn_range(first: Option<Self>) -> Range<u32> {
        match first {
            Some(Self::Window(window)) => window,
            Some(Self::SnappedPageFill(_)) | None => 0..u32::MAX,
        }
    }
}

// Whether `ops` holds the segment's whole op list, or the ops `WindowCut`
// already filtered to `scissor` (and whether any kept op is an image or shadow).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum OpsScope {
    #[default]
    Whole,
    CutPlain,
    CutMixed,
}

/// One scene's contribution to a pass: its ops in z order, the composites
/// resolved for it, where its device space origin sits in the target's
/// scene space, the target pixels it may touch (the whole target when
/// `None`), the transform its device space is drawn under: the identity,
/// except for a layer drawn in place, whose segments carry no composites,
/// and the scale from its scene's logical space to device pixels.
#[derive(Clone)]
pub(crate) struct PassSegment<'a> {
    pub(crate) scene: SceneView<'a>,
    pub(crate) ops: &'a [DrawOp],
    pub(crate) composites: &'a [ResolvedComposite],
    pub(crate) offset: [f32; 2],
    pub(crate) scissor: Option<(u32, u32, u32, u32)>,
    pub(crate) first_run_window: Option<FirstRun>,
    pub(crate) transform: SegmentTransform,
    pub(crate) scale: f32,
    pub(crate) ops_scope: OpsScope,
}

impl<'a> PassSegment<'a> {
    // All of `scene`'s ops, with no composites or scissor, untransformed.
    pub(crate) fn plain(scene: SceneView<'a>, offset: [f32; 2], scale: f32) -> Self {
        Self {
            scene,
            ops: scene.draw_ops(),
            composites: &[],
            offset,
            scissor: None,
            first_run_window: None,
            transform: SegmentTransform::Identity,
            scale,
            ops_scope: OpsScope::Whole,
        }
    }
}

/// How the segments of a pass lie: in order, each over the ones before it,
/// or side by side, as the members of an atlas lie, each within its
/// scissor, which no other segment's touches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SegmentLayout {
    Stacked,
    // Side-by-side members drawn under one fixed power-of-two viewport, so
    // clip-space division stays exact for every atlas size.
    SideBySide { viewport: (u32, u32) },
}

impl SegmentLayout {
    pub(super) fn viewport(self) -> Option<(u32, u32)> {
        match self {
            Self::Stacked => None,
            Self::SideBySide { viewport } => Some(viewport),
        }
    }
}

fn is_member_fields(
    transform: &SegmentTransform,
    composites_empty: bool,
    has_scissor: bool,
    offset: [f32; 2],
) -> bool {
    transform.is_identity()
        && composites_empty
        && has_scissor
        && whole::is_whole(offset[0])
        && whole::is_whole(offset[1])
}

#[derive(Clone, Copy)]
pub(crate) enum OpsSpan {
    Empty,
    Layer(usize, usize),
    Deferred(usize, usize),
    Scratch(usize, usize),
}

impl OpsSpan {
    #[inline]
    fn resolve<'s>(
        self,
        scene: SceneView<'s>,
        deferred: &'s [DrawOp],
        scratch: &'s [DrawOp],
    ) -> &'s [DrawOp] {
        match self {
            Self::Empty => &[],
            Self::Layer(start, end) => &scene.draw_ops()[start..end],
            Self::Deferred(start, end) => &deferred[start..end],
            Self::Scratch(start, end) => &scratch[start..end],
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum CompositesSpan {
    Pending(usize, usize),
    Scratch(usize, usize),
}

impl CompositesSpan {
    #[inline]
    fn resolve<'s>(
        self,
        pending: &'s [ResolvedComposite],
        scratch: &'s [ResolvedComposite],
    ) -> &'s [ResolvedComposite] {
        match self {
            Self::Pending(start, end) => &pending[start..end],
            Self::Scratch(start, end) => &scratch[start..end],
        }
    }
}

#[derive(Clone)]
pub(crate) struct PassSegmentSpec {
    pub(crate) scene: Option<LayerIndex>,
    pub(crate) ops: OpsSpan,
    pub(crate) composites: CompositesSpan,
    pub(crate) offset: [f32; 2],
    pub(crate) scissor: Option<(u32, u32, u32, u32)>,
    pub(crate) first_run_window: Option<FirstRun>,
    pub(crate) transform: SegmentTransform,
    pub(crate) scale: f32,
}

impl PassSegmentSpec {
    #[inline]
    pub(crate) fn resolve<'s>(
        &self,
        root: SceneView<'s>,
        deferred: &'s [DrawOp],
        pending: &'s [ResolvedComposite],
        scratch_ops: &'s [DrawOp],
        scratch_composites: &'s [ResolvedComposite],
    ) -> PassSegment<'s> {
        let scene = match self.scene {
            Some(layer) => root.resolve(layer),
            None => root.empty(),
        };
        PassSegment {
            scene,
            ops: self.ops.resolve(scene, deferred, scratch_ops),
            composites: self.composites.resolve(pending, scratch_composites),
            offset: self.offset,
            scissor: self.scissor,
            first_run_window: self.first_run_window.clone(),
            transform: self.transform,
            scale: self.scale,
            ops_scope: OpsScope::Whole,
        }
    }
}

#[derive(Default)]
pub(crate) struct PassSegmentScratch {
    pub(crate) ops: FrameScratch<DrawOp>,
    pub(crate) composites: FrameScratch<ResolvedComposite>,
    pub(crate) specs: FrameScratch<PassSegmentSpec>,
}

impl PassSegmentScratch {
    pub(crate) fn clear(&mut self) {
        self.ops.clear();
        self.composites.clear();
        self.specs.clear();
    }

    pub(crate) fn end_frame(&mut self) {
        self.ops.end_frame();
        self.composites.end_frame();
        self.specs.end_frame();
    }

    pub(crate) fn view<'s>(
        &'s self,
        root: SceneView<'s>,
        deferred: &'s [DrawOp],
        pending: &'s [ResolvedComposite],
    ) -> PassSegments<'s> {
        PassSegments::Indexed {
            root,
            deferred,
            pending,
            ops: &self.ops,
            composites: &self.composites,
            specs: &self.specs,
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum PassSegments<'s> {
    Slice(&'s [PassSegment<'s>]),
    Indexed {
        root: SceneView<'s>,
        deferred: &'s [DrawOp],
        pending: &'s [ResolvedComposite],
        ops: &'s [DrawOp],
        composites: &'s [ResolvedComposite],
        specs: &'s [PassSegmentSpec],
    },
}

impl<'s> From<&'s [PassSegment<'s>]> for PassSegments<'s> {
    #[inline]
    fn from(slice: &'s [PassSegment<'s>]) -> Self {
        Self::Slice(slice)
    }
}

impl<'s, const N: usize> From<&'s [PassSegment<'s>; N]> for PassSegments<'s> {
    #[inline]
    fn from(slice: &'s [PassSegment<'s>; N]) -> Self {
        Self::Slice(slice.as_slice())
    }
}

impl<'s> PassSegments<'s> {
    #[inline]
    pub(super) fn len(self) -> usize {
        match self {
            Self::Slice(slice) => slice.len(),
            Self::Indexed { specs, .. } => specs.len(),
        }
    }

    #[inline]
    pub(super) fn at(self, index: usize) -> PassSegment<'s> {
        match self {
            Self::Slice(slice) => slice[index].clone(),
            Self::Indexed {
                root,
                deferred,
                pending,
                ops,
                composites,
                specs,
            } => specs[index].resolve(root, deferred, pending, ops, composites),
        }
    }

    #[inline]
    pub(super) fn first(self) -> Option<PassSegment<'s>> {
        (self.len() > 0).then(|| self.at(0))
    }

    #[inline]
    pub(super) fn slice(self, range: Range<usize>) -> Self {
        match self {
            Self::Slice(slice) => Self::Slice(&slice[range]),
            Self::Indexed {
                root,
                deferred,
                pending,
                ops,
                composites,
                specs,
            } => Self::Indexed {
                root,
                deferred,
                pending,
                ops,
                composites,
                specs: &specs[range],
            },
        }
    }

    #[inline]
    pub(super) fn composites_at(self, index: usize) -> Option<&'s [ResolvedComposite]> {
        match self {
            Self::Slice(slice) => slice.get(index).map(|segment| segment.composites),
            Self::Indexed {
                pending,
                composites,
                specs,
                ..
            } => specs
                .get(index)
                .map(|spec| spec.composites.resolve(pending, composites)),
        }
    }

    #[inline]
    pub(super) fn is_member_at(&self, index: usize) -> bool {
        match self {
            Self::Slice(slice) => {
                let s = &slice[index];
                is_member_fields(
                    &s.transform,
                    s.composites.is_empty(),
                    s.scissor.is_some(),
                    s.offset,
                )
            }
            Self::Indexed { specs, .. } => {
                let s = &specs[index];
                let empty = match s.composites {
                    CompositesSpan::Pending(a, b) | CompositesSpan::Scratch(a, b) => a == b,
                };
                is_member_fields(&s.transform, empty, s.scissor.is_some(), s.offset)
            }
        }
    }

    #[inline]
    pub(super) fn ops_len_at(&self, index: usize) -> usize {
        match self {
            Self::Slice(slice) => slice[index].ops.len(),
            Self::Indexed { specs, .. } => match specs[index].ops {
                OpsSpan::Empty => 0,
                OpsSpan::Layer(a, b) | OpsSpan::Deferred(a, b) | OpsSpan::Scratch(a, b) => b - a,
            },
        }
    }

    #[inline]
    pub(super) fn single(&self) -> Option<PassSegment<'s>> {
        (self.len() == 1).then(|| self.at(0))
    }

    #[inline]
    pub(super) fn max_ops(&self) -> usize {
        (0..self.len())
            .map(|i| self.ops_len_at(i))
            .max()
            .unwrap_or(0)
    }

    #[inline]
    pub(crate) fn iter(self) -> impl ExactSizeIterator<Item = PassSegment<'s>> {
        (0..self.len()).map(move |index| self.at(index))
    }
}
