// The lists that the layers of one nesting depth write their draws into.
// The walk keeps one layer of a depth open at a time, so each layer's draws
// lie in one range of every list of its bank, and the bank pushes the draws
// of the layer open at its depth.

use std::{ops::Range, sync::Arc};

use cranpose_core::{NodeId, collections::growth_slack::GrowthSlack};
use cranpose_ui_graphics::{DrawPrimitive, Point, Recorded, ShapeRecorder};

use super::draw_marks::{DrawsMark, DrawsSince, ShadowMark};
use crate::{
    collect::ChildLayer,
    retained_pass::{RetainedChunkRef, RetainedSpan},
    scene::{
        BackdropLayer, DrawOp, DrawOpKind, EffectLayer, ImageDraw, Placement, RRectShadowDraw,
        RunDraw, ShadowDraw, TextDraw,
    },
};

// A bank gives back the room a burst of draws left in its lists once this
// many frames in a row drew into less than a quarter of it.
const ROOMY_FRAMES: u8 = 8;
// The bytes of room a bank keeps however few draws a frame takes.
const ROOM_KEPT: usize = 64 * 1024;

// The primitives a layer pushes one by one, recorded together under the
// placement they share until one arrives under another placement or
// something else takes a z between them.
pub(crate) struct LooseRun {
    pub(super) recorder: ShapeRecorder,
    pub(super) placement: Placement,
}

impl Default for LooseRun {
    fn default() -> Self {
        Self {
            recorder: ShapeRecorder::default(),
            placement: Placement::at(Point::default(), None, None),
        }
    }
}

#[derive(Default)]
pub(crate) struct SceneBank {
    pub(super) runs: Vec<RunDraw>,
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
    // The loose primitives of the layer open at this depth.
    pub(super) loose: LooseRun,
    // The z the next draw of the layer open at this depth takes.
    next_z: usize,
    // Recorders of shadows the bank drew before, cleared for the next.
    pub(super) shadow_recorders: Vec<Arc<ShapeRecorder>>,
    // The frames in a row whose draws took less than a quarter of the
    // lists' room.
    roomy_frames: u8,
    // The bank of the next depth, once a layer that deep was written.
    pub(super) deeper: Option<Box<Self>>,
}

// A draw's place in its bank's list of draws of its kind, which a draw op
// names it by. It holds for one frame's scenes, so it neither compares nor
// hashes: no key that outlives the frame can take it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct DrawIndex(pub(super) usize);

impl DrawIndex {
    #[cfg(test)]
    pub(crate) const fn at(index: usize) -> Self {
        Self(index)
    }
}

// Where every list of a bank stands: the lengths at a moment, which start
// or end a layer's part.
#[derive(Clone, Copy, Default)]
pub(crate) struct ListMarks {
    pub(super) runs: usize,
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
    fn push_drawn<T>(
        &mut self,
        draw: T,
        list: impl FnOnce(&mut Self) -> &mut Vec<T>,
        kind: impl FnOnce(DrawIndex) -> DrawOpKind,
    ) {
        let z_index = self.take_z();
        let draws = list(self);
        let index = DrawIndex(draws.len());
        draws.push(draw);
        self.draw_ops.push(DrawOp {
            z_index,
            kind: kind(index),
        });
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
        if !self.loose.recorder.is_empty() && self.loose.placement != placement {
            self.flush_loose();
        }
        self.loose.placement = placement;
        if let Recorded::Other(other) = self.loose.recorder.push_primitive(primitive) {
            unreachable!("only shapes join a loose run, not {other:?}");
        }
    }

    #[inline]
    pub(crate) fn flush_loose(&mut self) {
        if !self.loose.recorder.is_empty() {
            self.push_loose_run();
        }
    }

    #[inline(never)]
    fn push_loose_run(&mut self) {
        let Some(run) = RunDraw::whole(
            Arc::new(std::mem::take(&mut self.loose.recorder)),
            self.loose.placement.clone(),
        ) else {
            return;
        };
        self.push_run_unflushed(run);
    }

    pub(crate) fn push_run(&mut self, run: RunDraw) {
        self.flush_loose();
        self.push_run_unflushed(run);
    }

    fn push_run_unflushed(&mut self, run: RunDraw) {
        self.push_drawn(run, |bank| &mut bank.runs, DrawOpKind::Run);
    }

    pub(crate) fn push_image(&mut self, draw: ImageDraw) {
        self.flush_loose();
        let draw = ImageDraw {
            alpha: draw.alpha.clamp(0.0, 1.0),
            ..draw
        };
        self.push_drawn(draw, |bank| &mut bank.images, DrawOpKind::Image);
    }

    pub(crate) fn push_text(&mut self, draw: TextDraw) {
        self.flush_loose();
        self.push_drawn(draw, |bank| &mut bank.texts, DrawOpKind::Text);
    }

    pub(crate) fn take_shadow_recorder(&mut self) -> Arc<ShapeRecorder> {
        self.shadow_recorders.pop().unwrap_or_default()
    }

    pub(crate) fn push_shadow_draw(&mut self, mut draw: ShadowDraw) {
        self.flush_loose();
        if !draw.requires_surface() {
            for text in &mut draw.texts {
                text.node_id = NodeId(usize::MAX);
            }
        }
        draw.z_index = self.next_z;
        self.push_drawn(draw, |bank| &mut bank.shadow_draws, DrawOpKind::Shadow);
    }

    pub(crate) fn push_rrect_shadow(&mut self, draw: RRectShadowDraw) {
        self.flush_loose();
        self.push_drawn(
            draw,
            |bank| &mut bank.rrect_shadows,
            DrawOpKind::RRectShadow,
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
            DrawOpKind::RetainedChunk,
        );
    }

    pub(super) fn marks(&self) -> ListMarks {
        ListMarks {
            runs: self.runs.len(),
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
        self.recycle_shadows(marks.shadow_draws);
        self.runs.truncate(marks.runs);
        self.images.truncate(marks.images);
        self.texts.truncate(marks.texts);
        self.rrect_shadows.truncate(marks.rrect_shadows);
        self.draw_ops.truncate(marks.draw_ops);
        self.retained_chunks.truncate(marks.retained_chunks);
        self.retained_spans.truncate(marks.retained_spans);
        self.effect_layers.truncate(marks.effect_layers);
        self.backdrop_layers.truncate(marks.backdrop_layers);
        self.children.truncate(marks.children);
        self.loose.recorder.clear();
    }

    // Drops every draw, keeping the lists' room, after it gives back what
    // a burst left past what recent frames take.
    pub(super) fn clear(&mut self) {
        self.settle_room();
        self.truncate(&ListMarks::default());
    }

    // Keeps the recorders of the shadows past `from` that nothing else
    // holds, cleared, for the shadows of later frames, up to twice the
    // shadows the bank holds room for.
    fn recycle_shadows(&mut self, from: usize) {
        let recorder_limit = self.shadow_draws.capacity().saturating_mul(2);
        for shadow in self.shadow_draws.drain(from..) {
            for mut run in [shadow.shapes, shadow.post_blur_cutouts]
                .into_iter()
                .flatten()
            {
                if self.shadow_recorders.len() < recorder_limit
                    && let Some(recorder) = Arc::get_mut(&mut run.recorder)
                {
                    recorder.clear();
                    self.shadow_recorders.push(run.recorder);
                }
            }
        }
    }

    // Gives back the room a burst of draws left in the lists, once eight
    // frames in a row drew into less than a quarter of it: a bank kept while
    // frames go on, which no rest trims, would hold for good the room of the
    // largest frame it ever carried. Called with the frame's draws still in
    // the lists.
    fn settle_room(&mut self) {
        if !self.roomy() {
            self.roomy_frames = 0;
            return;
        }
        self.roomy_frames += 1;
        if self.roomy_frames < ROOMY_FRAMES {
            return;
        }
        self.roomy_frames = 0;
        self.give_back_room();
    }

    // Gives back at rest the room past the lists' draws, and the kept
    // shadow recorders.
    pub(super) fn trim(&mut self) {
        self.give_back_room();
        self.shadow_recorders.clear();
        self.shadow_recorders.trim_growth_slack();
    }

    // Gives back the room past the lists' draws, past an eighth of them.
    fn give_back_room(&mut self) {
        self.runs.trim_growth_slack();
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
    }

    // Whether the lists keep more than four times the room the frame's
    // draws take, and more than `ROOM_KEPT`.
    fn roomy(&self) -> bool {
        let (used, kept) = self.room();
        kept > ROOM_KEPT && kept > used.saturating_mul(4)
    }

    // The bytes the lists' draws take, and the bytes of room they keep.
    fn room(&self) -> (usize, usize) {
        fn bytes<T>(list: &Vec<T>) -> (usize, usize) {
            let size = size_of::<T>();
            (list.len() * size, list.capacity() * size)
        }
        [
            bytes(&self.runs),
            bytes(&self.images),
            bytes(&self.texts),
            bytes(&self.shadow_draws),
            bytes(&self.rrect_shadows),
            bytes(&self.draw_ops),
            bytes(&self.effect_layers),
            bytes(&self.backdrop_layers),
            bytes(&self.children),
        ]
        .into_iter()
        .fold((0, 0), |(used, kept), (u, k)| (used + u, kept + k))
    }
}
