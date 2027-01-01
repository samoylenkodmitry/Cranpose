// The lists that the layers of one nesting depth write their draws into.
// The walk keeps one layer of a depth open at a time, so each layer's draws
// lie in one range of every list of its bank, and the bank pushes the draws
// of the layer open at its depth.

use std::{ops::Range, sync::Arc};

use cranpose_core::{NodeId, collections::growth_slack::GrowthSlack};
use cranpose_render_common::scene_store::SolidFill;
use cranpose_ui_graphics::{DrawPrimitive, Point, Recorded, ShapeRecorder};

use super::{
    draw_marks::{DrawsMark, DrawsSince, ShadowMark},
    recorder_pool::RecorderPool,
    room_retention::{RoomRetention, room},
};
use crate::{
    collect::{ChildExtras, ChildLayer},
    retained_pass::{RetainedChunkRef, RetainedSpan},
    scene::{
        BackdropLayer, DRAW_OP_TAG_IMAGE, DRAW_OP_TAG_RETAINED_CHUNK, DRAW_OP_TAG_RRECT_SHADOW,
        DRAW_OP_TAG_RUN, DRAW_OP_TAG_SHADOW, DRAW_OP_TAG_SOLID_FILL, DRAW_OP_TAG_TEXT, DrawOp,
        EffectLayer, ImageDraw, Placement, RRectShadowDraw, RunDraw, ShadowDraw, SolidFillDraw,
        TextDraw,
    },
};

// The primitives a layer pushes one by one, recorded together under the
// placement they share until one arrives under another placement or
// something else takes a z between them.
pub(crate) struct LooseRun {
    pub(super) recorder: Option<Arc<ShapeRecorder>>,
    pub(super) placement: Placement,
}

impl Default for LooseRun {
    fn default() -> Self {
        Self {
            recorder: None,
            placement: Placement::at(Point::default(), None, None),
        }
    }
}

#[derive(Default)]
pub(crate) struct SceneBank {
    pub(super) runs: Vec<RunDraw>,
    pub(super) solid_fills: Vec<SolidFillDraw>,
    pub(super) images: Vec<ImageDraw>,
    pub(super) texts: Vec<TextDraw>,
    pub(super) shadow_draws: Vec<ShadowDraw>,
    pub(super) rrect_shadows: Vec<RRectShadowDraw>,
    pub(super) draw_ops: Vec<DrawOp>,
    pub(super) retained_chunks: Vec<RetainedChunkRef>,
    pub(super) retained_spans: Vec<RetainedSpan>,
    pub(super) effect_layers: Vec<EffectLayer>,
    pub(super) backdrop_layers: Vec<BackdropLayer>,
    pub(super) children: Vec<ChildLayer>,
    // What the children that have an effect, a backdrop or meshes composite
    // with, in the order of those children.
    pub(super) child_extras: Vec<ChildExtras>,
    // The loose primitives of the layer open at this depth.
    pub(super) loose: LooseRun,
    // The z the next draw of the layer open at this depth takes.
    next_z: usize,
    // Recorders of shadows the bank drew before, cleared for the next.
    recorders: RecorderPool,
    // Recorders of loose shape runs the bank flushed before, cleared for the next.
    loose_recorders: RecorderPool,
    // Whether any run in the list is a loose one, whose recorder goes back.
    holds_loose_runs: bool,
    // When the room a burst of draws left in the lists goes back.
    retention: RoomRetention,
    // The bank of the next depth, once a layer that deep was written.
    pub(super) deeper: Option<Box<Self>>,
}

// A draw's place in its bank's list of draws of its kind, which a draw op
// names it by. It holds for one frame's scenes, so it neither compares nor
// hashes: no key that outlives the frame can take it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct DrawIndex(u32);

impl DrawIndex {
    #[inline]
    pub(crate) const fn from_raw(raw: u32) -> Self {
        Self(raw)
    }

    #[cfg(test)]
    #[inline]
    pub(crate) const fn raw(self) -> u32 {
        self.0
    }

    #[inline]
    pub(super) const fn index(self) -> usize {
        self.0 as usize
    }

    #[cfg(test)]
    pub(crate) fn at(index: usize) -> Self {
        Self(u32::try_from(index).expect("test draw index fits in u32"))
    }
}

// Where every list of a bank stands: the lengths at a moment, which start
// or end a layer's part.
#[derive(Clone, Copy, Default)]
pub(crate) struct ListMarks {
    pub(super) runs: usize,
    pub(super) solid_fills: usize,
    pub(super) images: usize,
    pub(super) texts: usize,
    pub(super) shadow_draws: usize,
    pub(super) rrect_shadows: usize,
    pub(super) draw_ops: usize,
    pub(super) retained_chunks: usize,
    pub(super) retained_spans: usize,
    pub(super) effect_layers: usize,
    pub(super) backdrop_layers: usize,
    pub(super) children: usize,
}

// A layer's part of its bank: from `start` to `end` of every list.
pub(crate) struct LayerNode {
    pub(super) depth: u32,
    pub(super) start: ListMarks,
    pub(super) end: ListMarks,
    pub(super) has_backdrop: bool,
}

const NO_MARKS: ListMarks = ListMarks {
    runs: 0,
    solid_fills: 0,
    images: 0,
    texts: 0,
    shadow_draws: 0,
    rrect_shadows: 0,
    draw_ops: 0,
    retained_chunks: 0,
    retained_spans: 0,
    effect_layers: 0,
    backdrop_layers: 0,
    children: 0,
};

// A layer with no draws, its part empty in any bank.
pub(super) static EMPTY_LAYER: LayerNode = LayerNode {
    depth: 0,
    start: NO_MARKS,
    end: NO_MARKS,
    has_backdrop: false,
};

impl LayerNode {
    #[inline]
    pub(super) fn part(&self, list: impl Fn(&ListMarks) -> usize) -> Range<usize> {
        list(&self.start)..list(&self.end)
    }
}

impl SceneBank {
    // Calls `each` with this bank and every deeper one, by depth from this
    // one's.
    pub(super) fn for_each_depth(&mut self, mut each: impl FnMut(usize, &mut Self)) {
        let mut bank = self;
        for depth in 0.. {
            each(depth, bank);
            let Some(deeper) = bank.deeper.as_deref_mut() else {
                return;
            };
            bank = deeper;
        }
    }

    // Starts the parts of a layer opened at this depth, its first draw at
    // z 0: where the lists stand.
    pub(super) fn open_layer(&mut self) -> ListMarks {
        self.next_z = 0;
        self.marks()
    }

    // Pushes `draw` onto the list `list` picks, and a draw op of `kind` at
    // the next z that draws it.
    #[inline]
    fn push_drawn<T>(&mut self, draw: T, list: impl FnOnce(&mut Self) -> &mut Vec<T>, tag: u32) {
        let z_index = self.take_z();
        let draws = list(self);
        let index = draws.len();
        draws.push(draw);
        self.draw_ops.push(DrawOp::from_parts(z_index, tag, index));
    }

    // Where the draws that take a snap anchor stand.
    pub(crate) fn draws_mark(&self) -> DrawsMark {
        DrawsMark {
            images: self.images.len(),
            texts: self.texts.len(),
            shadow_draws: self.shadow_draws.len(),
            rrect_shadows: self.shadow_mark(),
            effect_layers: self.effect_layers.len(),
        }
    }

    // Where the rounded-rect shadows stand.
    pub(crate) fn shadow_mark(&self) -> ShadowMark {
        ShadowMark(self.rrect_shadows.len())
    }

    // The rounded-rect shadows pushed since `mark`, a mark of the open
    // layer.
    pub(crate) fn shadows_since(&mut self, mark: ShadowMark) -> &mut [RRectShadowDraw] {
        &mut self.rrect_shadows[mark.0..]
    }

    // The draws pushed since `mark`, a mark of the open layer.
    pub(crate) fn draws_since(&mut self, mark: DrawsMark) -> DrawsSince<'_> {
        DrawsSince {
            images: &mut self.images[mark.images..],
            texts: &mut self.texts[mark.texts..],
            shadow_draws: &mut self.shadow_draws[mark.shadow_draws..],
            rrect_shadows: &mut self.rrect_shadows[mark.rrect_shadows.0..],
            effect_layers: &mut self.effect_layers[mark.effect_layers..],
        }
    }

    // The z the next draw takes, after the loose run before it.
    pub(crate) fn next_z(&mut self) -> usize {
        self.flush_loose();
        self.next_z
    }

    // Passes over the z that [`Self::next_z`] returned, which a child
    // layer took.
    pub(crate) fn advance_z(&mut self) {
        self.next_z += 1;
    }

    pub(super) fn take_z(&mut self) -> usize {
        let z_index = self.next_z;
        self.next_z += 1;
        z_index
    }

    pub(crate) fn push_loose(&mut self, primitive: DrawPrimitive, placement: Placement) {
        if self
            .loose
            .recorder
            .as_ref()
            .is_some_and(|recorder| !recorder.is_empty())
            && self.loose.placement != placement
        {
            self.flush_loose();
        }
        self.loose.placement = placement;
        let recorder = self
            .loose
            .recorder
            .get_or_insert_with(|| self.loose_recorders.take());
        let recorder = Arc::get_mut(recorder).expect("unflushed loose recorder is uniquely owned");
        if let Recorded::Other(other) = recorder.push_primitive(primitive) {
            unreachable!("only shapes join a loose run, not {other:?}");
        }
    }

    #[inline]
    pub(crate) fn flush_loose(&mut self) {
        if self
            .loose
            .recorder
            .as_ref()
            .is_some_and(|recorder| !recorder.is_empty())
        {
            self.push_loose_run();
        }
    }

    #[inline(never)]
    fn push_loose_run(&mut self) {
        let Some(recorder) = self.loose.recorder.take() else {
            return;
        };
        let Some(run) = RunDraw::whole(recorder, self.loose.placement.clone()) else {
            return;
        };
        self.holds_loose_runs = true;
        self.push_run_unflushed(run);
    }

    pub(crate) fn push_run(&mut self, run: RunDraw) {
        self.flush_loose();
        self.push_run_unflushed(run);
    }

    pub(crate) fn push_run_unflushed(&mut self, run: RunDraw) {
        self.push_drawn(run, |bank| &mut bank.runs, DRAW_OP_TAG_RUN);
    }

    pub(crate) fn push_solid_fill(&mut self, fill: SolidFill, placement: Placement) {
        self.flush_loose();
        self.push_solid_fill_unflushed(fill, placement);
    }

    pub(crate) fn push_solid_fill_unflushed(&mut self, fill: SolidFill, placement: Placement) {
        self.push_drawn(
            SolidFillDraw { fill, placement },
            |bank| &mut bank.solid_fills,
            DRAW_OP_TAG_SOLID_FILL,
        );
    }

    pub(crate) fn push_image(&mut self, draw: ImageDraw) {
        self.flush_loose();
        let draw = ImageDraw {
            alpha: draw.alpha.clamp(0.0, 1.0),
            ..draw
        };
        self.push_drawn(draw, |bank| &mut bank.images, DRAW_OP_TAG_IMAGE);
    }

    pub(crate) fn push_text(&mut self, draw: TextDraw) {
        self.flush_loose();
        self.push_text_unflushed(draw);
    }

    pub(crate) fn push_text_unflushed(&mut self, draw: TextDraw) {
        self.push_drawn(draw, |bank| &mut bank.texts, DRAW_OP_TAG_TEXT);
    }

    pub(crate) fn take_shadow_recorder(&mut self) -> Arc<ShapeRecorder> {
        self.recorders.take()
    }

    pub(crate) fn push_shadow_draw(&mut self, mut draw: ShadowDraw) {
        self.flush_loose();
        if !draw.requires_surface() {
            for text in &mut draw.texts {
                text.node_id = NodeId(usize::MAX);
            }
        }
        draw.z_index = self.next_z;
        self.push_drawn(draw, |bank| &mut bank.shadow_draws, DRAW_OP_TAG_SHADOW);
    }

    pub(crate) fn push_rrect_shadow(&mut self, draw: RRectShadowDraw) {
        self.flush_loose();
        self.push_drawn(
            draw,
            |bank| &mut bank.rrect_shadows,
            DRAW_OP_TAG_RRECT_SHADOW,
        );
    }

    pub(crate) fn push_effect_layer(&mut self, layer: EffectLayer) {
        self.flush_loose();
        self.effect_layers.push(layer);
    }

    pub(crate) fn push_retained_chunk(&mut self, chunk: RetainedChunkRef) {
        self.flush_loose();
        self.push_drawn(
            chunk,
            |bank| &mut bank.retained_chunks,
            DRAW_OP_TAG_RETAINED_CHUNK,
        );
    }

    pub(super) fn marks(&self) -> ListMarks {
        ListMarks {
            runs: self.runs.len(),
            solid_fills: self.solid_fills.len(),
            images: self.images.len(),
            texts: self.texts.len(),
            shadow_draws: self.shadow_draws.len(),
            rrect_shadows: self.rrect_shadows.len(),
            draw_ops: self.draw_ops.len(),
            retained_chunks: self.retained_chunks.len(),
            retained_spans: self.retained_spans.len(),
            effect_layers: self.effect_layers.len(),
            backdrop_layers: self.backdrop_layers.len(),
            children: self.children.len(),
        }
    }

    // Drops the draws past `marks`, those of layers written after them.
    pub(super) fn truncate(&mut self, marks: &ListMarks) {
        self.truncate_keeping(marks, (self.recorder_limit(), self.loose_recorder_limit()));
    }

    // Drops the draws past `marks`, keeping their shadows' and loose runs'
    // recorders while their pools hold fewer than their limits.
    fn truncate_keeping(&mut self, marks: &ListMarks, (shadow_limit, loose_limit): (usize, usize)) {
        self.recycle_shadows(marks.shadow_draws, shadow_limit);
        self.recycle_loose_runs(marks.runs, loose_limit);
        self.solid_fills.truncate(marks.solid_fills);
        self.images.truncate(marks.images);
        self.texts.truncate(marks.texts);
        self.rrect_shadows.truncate(marks.rrect_shadows);
        self.draw_ops.truncate(marks.draw_ops);
        self.retained_chunks.truncate(marks.retained_chunks);
        self.retained_spans.truncate(marks.retained_spans);
        self.effect_layers.truncate(marks.effect_layers);
        self.backdrop_layers.truncate(marks.backdrop_layers);
        self.truncate_children(marks.children);
        if let Some(recorder) = self.loose.recorder.take() {
            self.loose_recorders.give_back(recorder, loose_limit);
        }
    }

    // Drops the children past `len` and their extras: those of the first
    // child dropped that has any, and after.
    fn truncate_children(&mut self, len: usize) {
        if len == 0 {
            self.child_extras.clear();
        } else if let Some(first) = self
            .children
            .get(len..)
            .and_then(|dropped| dropped.iter().find_map(|child| child.extras))
        {
            self.child_extras.truncate(first.index());
        }
        self.children.truncate(len);
    }

    // Drops every draw, keeping the lists' room and the pooled recorders,
    // after each gives back what a burst left past what recent frames take.
    // The frame's draws give back their recorders against the room the
    // frame had, not the room a burst's settle leaves: the pool keeps them
    // and lets the older ones go as it settles.
    pub(super) fn clear(&mut self) {
        let limits = (self.recorder_limit(), self.loose_recorder_limit());
        self.settle_room();
        self.truncate_keeping(&ListMarks::default(), limits);
        self.recorders.settle();
        self.loose_recorders.settle();
    }

    // The recorders the bank keeps: twice the shadows it holds room for.
    fn recorder_limit(&self) -> usize {
        self.shadow_draws.capacity().saturating_mul(2)
    }

    // The loose-run recorders the bank keeps: one per run slot it holds room for.
    fn loose_recorder_limit(&self) -> usize {
        self.runs.capacity()
    }

    // Keeps the recorders of loose runs past `from` that nothing else holds,
    // cleared, for later frames while the pool holds fewer than `limit`.
    // Every other run draws from a recorder of the scene.
    fn recycle_loose_runs(&mut self, from: usize, limit: usize) {
        if !self.holds_loose_runs {
            self.runs.truncate(from);
            return;
        }
        for run in self.runs.drain(from..) {
            self.loose_recorders.give_back(run.recorder, limit);
        }
        self.holds_loose_runs = from > 0;
    }

    // Keeps the recorders of the shadows past `from` that nothing else
    // holds, cleared, for the shadows of later frames, while the pool holds
    // fewer than `limit`.
    fn recycle_shadows(&mut self, from: usize, limit: usize) {
        for shadow in self.shadow_draws.drain(from..) {
            for run in [shadow.shapes, shadow.post_blur_cutouts]
                .into_iter()
                .flatten()
            {
                self.recorders.give_back(run.recorder, limit);
            }
        }
    }

    // Gives back the room a burst of draws left in the lists, as
    // `RoomRetention` judges it. Called with the frame's draws still in the
    // lists.
    fn settle_room(&mut self) {
        if self.retention.settle(self.room()) {
            self.give_back_room();
        }
    }

    // Gives back at rest the room past the lists' draws, and the kept
    // recorders.
    pub(super) fn trim(&mut self) {
        self.give_back_room();
        self.recorders.trim();
        self.loose_recorders.trim();
    }

    // Gives back the room past the lists' draws, past an eighth of them.
    fn give_back_room(&mut self) {
        self.runs.trim_growth_slack();
        self.solid_fills.trim_growth_slack();
        self.images.trim_growth_slack();
        self.texts.trim_growth_slack();
        self.shadow_draws.trim_growth_slack();
        self.rrect_shadows.trim_growth_slack();
        self.draw_ops.trim_growth_slack();
        self.retained_chunks.trim_growth_slack();
        self.retained_spans.trim_growth_slack();
        self.effect_layers.trim_growth_slack();
        self.backdrop_layers.trim_growth_slack();
        self.children.trim_growth_slack();
        self.child_extras.trim_growth_slack();
    }

    // Total text draws collected across this bank and every deeper bank.
    pub(super) fn total_texts(&self) -> usize {
        let mut total = 0;
        let mut bank = Some(self);
        while let Some(at) = bank {
            total += at.texts.len();
            bank = at.deeper.as_deref();
        }
        total
    }

    // The bytes of room the lists of this bank and of every deeper bank
    // keep, with the banks themselves.
    pub(super) fn heap_bytes(&self) -> usize {
        let mut bytes = 0;
        let mut bank = Some(self);
        while let Some(at) = bank {
            bytes += size_of::<Self>()
                + at.room().1
                + at.recorders.heap_bytes()
                + at.loose_recorders.heap_bytes();
            bank = at.deeper.as_deref();
        }
        bytes
    }

    // The bytes the lists' draws take, and the bytes of room they keep.
    fn room(&self) -> (usize, usize) {
        [
            room(&self.runs),
            room(&self.solid_fills),
            room(&self.images),
            room(&self.texts),
            room(&self.shadow_draws),
            room(&self.rrect_shadows),
            room(&self.draw_ops),
            room(&self.retained_chunks),
            room(&self.retained_spans),
            room(&self.effect_layers),
            room(&self.backdrop_layers),
            room(&self.children),
            room(&self.child_extras),
        ]
        .into_iter()
        .fold((0, 0), |(used, kept), (u, k)| (used + u, kept + k))
    }
}
