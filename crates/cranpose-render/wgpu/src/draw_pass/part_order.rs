use std::{iter::Peekable, ops::Range};

use super::{
    batch::{Batch, PassCmds},
    pass_segment::PassSegments,
    tracked_pass::DrawKind,
};
use crate::{effect_renderer::PreparedCompositeDraw, scissor::target_rects_overlap};

// How many batches are put in order together.
const WINDOW: usize = u64::BITS as usize;

// The batches of a pass in the order in which it draws them. A page drawn in
// several parts has shapes and texts in each one, and each card of a list has a
// shadow and a layer. Batches that share no pixel may change places, so those
// of one kind follow each other: a draw that comes after one of its kind keeps
// the pipeline and most of the bindings.
pub(super) fn in_draw_order<'a>(
    batches: &'a [Batch],
    cmds: PassCmds<'a>,
) -> impl Iterator<Item = &'a Batch> {
    batches
        .chunks(WINDOW)
        .flat_map(move |batches| DrawOrder::of(batches, cmds))
}

// Takes from `order` the shadows that one draw of `shadows` can draw too, whose
// instances follow its own, and returns the end of the instances of them all.
pub(super) fn joined_shadows<'a>(
    order: &mut Peekable<impl Iterator<Item = &'a Batch>>,
    shadows: &Batch,
) -> u32 {
    let Batch::Shadows {
        instances,
        uniform_slot,
        scissor,
        ..
    } = shadows
    else {
        unreachable!("only shadows join shadows");
    };
    let mut end = instances.end;
    while let Some(Batch::Shadows { instances, .. }) = order.next_if(|next| {
        matches!(next, Batch::Shadows { instances: more, uniform_slot: slot, scissor: cut, .. }
            if more.start == end && slot == uniform_slot && cut == scissor)
    }) {
        end = instances.end;
    }
    end
}

// Takes from `order` the layers of `texture` that the draw of `layer` can copy
// too, whose instances follow its own, and returns the instances of them all.
pub(super) fn joined_layers<'a>(
    order: &mut Peekable<impl Iterator<Item = &'a Batch>>,
    (layer, texture): (&PreparedCompositeDraw, &wgpu::BindGroup),
    segments: PassSegments<'_>,
) -> Range<u32> {
    let Some(start) = layer.texels() else {
        return 0..1;
    };
    let mut end = start + 1;
    while let Some(_joined) = order.next_if(|next| {
        matches!(next, Batch::Composite(slot, more)
            if more.texels() == Some(end)
                && layer.draws_with(more)
                && slot.bind_group(segments).is_ok_and(|group| group == texture))
    }) {
        end += 1;
    }
    start..end
}

struct DrawOrder<'a> {
    batches: &'a [Batch],
    cmds: PassCmds<'a>,
    // Whether any batch may change its place.
    apart: bool,
    // The batch that comes next, and the kind that this round draws.
    at: usize,
    kind: Option<DrawKind>,
    // The batches before `at` that wait for a later round.
    waits: u64,
    // The batches that this round looks at.
    round: u64,
}

impl<'a> DrawOrder<'a> {
    fn of(batches: &'a [Batch], cmds: PassCmds<'a>) -> Self {
        let apart = batches
            .windows(2)
            .any(|pair| !meet(&pair[0], &pair[1], cmds));
        Self {
            batches,
            cmds,
            apart,
            at: 0,
            kind: None,
            waits: 0,
            round: u64::MAX >> (WINDOW - batches.len()),
        }
    }
}

impl<'a> Iterator for DrawOrder<'a> {
    type Item = &'a Batch;

    fn next(&mut self) -> Option<&'a Batch> {
        if !self.apart {
            let batch = self.batches.get(self.at)?;
            self.at += 1;
            return Some(batch);
        }
        loop {
            if self.round == 0 {
                if self.waits == 0 {
                    return None;
                }
                self.round = std::mem::take(&mut self.waits);
                self.kind = None;
            }
            let at = self.round.trailing_zeros() as usize;
            let batch = &self.batches[at];
            let kind = *self.kind.get_or_insert_with(|| batch.kind());
            let mut waits = Bits(self.waits);
            if kind == batch.kind()
                && !waits.any(|before| meet(&self.batches[before], batch, self.cmds))
            {
                self.round &= self.round - 1;
                return Some(batch);
            }
            if batch.reach(self.cmds).is_none() {
                // Nothing after it may come before it.
                self.waits |= std::mem::take(&mut self.round);
            } else {
                self.waits |= 1 << at;
                self.round &= self.round - 1;
            }
        }
    }
}

// The places of the bits that are set, the lowest first.
struct Bits(u64);

impl Iterator for Bits {
    type Item = usize;

    fn next(&mut self) -> Option<usize> {
        let at = (self.0 != 0).then(|| self.0.trailing_zeros() as usize)?;
        self.0 &= self.0 - 1;
        Some(at)
    }
}

// Whether both batches may draw to one pixel.
fn meet(a: &Batch, b: &Batch, cmds: PassCmds<'_>) -> bool {
    match (a.reach(cmds), b.reach(cmds)) {
        (Some(a), Some(b)) => target_rects_overlap(a, b),
        _ => true,
    }
}
