use super::shape_reach::RunReach;
use crate::{
    render::{TargetRect, ViewportUniformParams},
    scissor::target_rects_overlap,
};

// Most reaches kept; past this the records count as reaching anywhere, so a
// draw checks a bounded list.
const MAX_REACHES: usize = 64;

// The target pixels the records the open arena chunk took since its paint
// was last drawn can colour. A draw that misses them may go ahead of that
// paint: the shadow under each card of a list then leaves the cards before
// it to paint in one draw. Records ask their reach only after a shadow drew
// since the paint, as one in a list of shadowed cards does, so a page with
// a shadow here and there pays nothing for it.
#[derive(Default)]
pub(super) struct Unpainted {
    reaches: Vec<TargetRect>,
    anywhere: bool,
    after_shadow: bool,
    // The uniform slot of the shadows drawn ahead of the records, and the
    // viewport it binds: later shadows drawn ahead of them take the same
    // place, so they join one draw.
    shadows: Option<(usize, ViewportUniformParams)>,
}

impl Unpainted {
    // Adds records that colour pixels of `reach` only, or any pixel without
    // one. Before a shadow drew, and once the records can colour any pixel,
    // they ask no reach.
    #[inline]
    pub(super) fn mark(&mut self, reach: &mut RunReach<'_, '_, '_>) {
        if self.anywhere {
            return;
        }
        if self.after_shadow {
            self.keep(reach);
        } else {
            self.anywhere = true;
        }
    }

    // Keeps the reach of records that follow a shadow. Only a shadow asks
    // it, so a scene without one keeps none.
    #[cold]
    #[inline(never)]
    fn keep(&mut self, reach: &mut RunReach<'_, '_, '_>) {
        let kept = self.reaches.len() < MAX_REACHES
            && (!reach.run.segment.scene.rrect_shadows().is_empty()
                || !reach.run.segment.composites.is_empty());
        match kept.then(|| reach.get()).flatten() {
            Some(reach) => self.reaches.push(reach),
            None => self.anywhere = true,
        }
    }

    // Adds records that can colour any pixel.
    pub(super) fn mark_anywhere(&mut self) {
        self.anywhere = true;
    }

    // Whether every draw misses the records, which colour no pixel, or none
    // does, as they can colour any; `None` when a draw must say what it
    // touches.
    pub(super) fn known_miss(&self) -> Option<bool> {
        if self.anywhere {
            Some(false)
        } else {
            self.reaches.is_empty().then_some(true)
        }
    }

    // Whether a draw touching `rect` shares no pixel with the records.
    pub(super) fn misses(&self, rect: TargetRect) -> bool {
        !self.anywhere
            && !self
                .reaches
                .iter()
                .any(|reach| target_rects_overlap(*reach, rect))
    }

    // Notes that a shadow drew: the records that follow it keep their reach.
    pub(super) fn follow_shadow(&mut self) {
        self.after_shadow = true;
    }

    // Whether a shadow drew since the paint: only then may the records
    // that follow it leave the paint open across the clips of cards.
    pub(super) fn follows_shadow(&self) -> bool {
        self.after_shadow
    }

    // The uniform slot of the shadows drawn ahead of the records under
    // `viewport`, if any are.
    pub(super) fn shadow_slot(&self, viewport: ViewportUniformParams) -> Option<usize> {
        self.shadows
            .filter(|(_, bound)| *bound == viewport)
            .map(|(slot, _)| slot)
    }

    // Notes that shadows drawn ahead of the records bind `slot` under `viewport`.
    pub(super) fn draw_shadows(&mut self, slot: usize, viewport: ViewportUniformParams) {
        self.shadows = Some((slot, viewport));
    }

    // Forgets the records, whose paint is drawn.
    pub(super) fn clear(&mut self) {
        self.reaches.clear();
        self.anywhere = false;
        self.after_shadow = false;
        self.shadows = None;
    }
}
