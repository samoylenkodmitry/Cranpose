use super::shape_reach::RunReach;
use crate::{
    render::{TargetRect, ViewportUniformParams},
    scissor::target_rects_overlap,
};

// Most runs kept, so a draw checks a bounded list. Past this the records count
// as reaching anywhere, and later records join only the newest draw.
const MAX_RUNS: usize = 64;

// The target pixels that one run's records can colour, and the newest of the
// chunk's draws since its last cut that holds one of them.
pub(super) struct RunPixels {
    reach: TargetRect,
    draw: usize,
}

// What the open arena chunk took since its paint was last drawn. A draw that
// misses its records may go ahead of that paint: the shadow under each card
// of a list then leaves the cards before it to paint in one draw. A run that
// misses the draws after an older one of its kind may join that one: the
// fills, the lines and the areas of the cards then take a draw each. The
// oldest draw blocks no run, so its records ask their reach only after a
// shadow drew since the paint. A page of one kind, with a shadow here and
// there, pays nothing for it.
#[derive(Default)]
pub(super) struct Unpainted {
    runs: Vec<RunPixels>,
    // The oldest draw that a later run may still join, and the newest draw.
    oldest: usize,
    newest: usize,
    anywhere: bool,
    after_shadow: bool,
    // The uniform slot of the shadows drawn ahead of the records, and the
    // viewport it binds: later shadows drawn ahead of them take the same
    // place, so they join one draw.
    shadows: Option<(usize, ViewportUniformParams)>,
}

impl Unpainted {
    // No records yet, in the room of an earlier pass's list.
    pub(super) fn reusing(runs: Vec<RunPixels>) -> Self {
        Self {
            runs,
            ..Self::default()
        }
    }

    // The room of its list, for a later pass.
    pub(super) fn into_room(mut self) -> Vec<RunPixels> {
        self.runs.clear();
        self.runs
    }

    // Adds the records of a run that colour pixels of `reach` only, whose
    // newest draw is `draw`. Those that no later shadow or run asks for ask no
    // reach.
    #[inline]
    pub(super) fn mark(&mut self, reach: &mut RunReach<'_, '_, '_>, draw: usize) {
        if draw > 0 || self.after_shadow && !self.anywhere {
            self.keep(reach, draw);
        } else {
            self.anywhere = true;
        }
    }

    // Keeps the reach of a run.
    #[inline(never)]
    fn keep(&mut self, reach: &mut RunReach<'_, '_, '_>, draw: usize) {
        // A run in the oldest draw blocks shadows and composites alone.
        if draw == 0
            && reach.run.segment.scene.rrect_shadows().is_empty()
            && reach.run.segment.composites.is_empty()
        {
            self.anywhere = true;
            return;
        }
        self.newest = self.newest.max(draw);
        let Some(reach) = reach.get() else {
            return;
        };
        if self.runs.len() == MAX_RUNS {
            self.runs.clear();
            self.oldest = self.newest;
            self.anywhere = true;
        } else {
            self.runs.push(RunPixels { reach, draw });
        }
    }

    // The oldest draw since the paint that records colouring pixels of
    // `reach` only may join: no draw after it shares a pixel with them.
    pub(super) fn oldest_draw(&self, reach: &mut RunReach<'_, '_, '_>) -> usize {
        let Some(reach) = reach.get() else {
            return self.oldest;
        };
        let mut oldest = self.oldest;
        for run in self.runs.iter().rev() {
            if oldest == self.newest {
                break;
            }
            if run.draw > oldest && target_rects_overlap(run.reach, reach) {
                oldest = run.draw;
            }
        }
        oldest
    }

    // Whether every draw misses the records, which colour no pixel, or none
    // does, as they can colour any; `None` when a draw must say what it
    // touches.
    pub(super) fn known_miss(&self) -> Option<bool> {
        if self.anywhere {
            Some(false)
        } else {
            self.runs.is_empty().then_some(true)
        }
    }

    // Whether a draw touching `rect` shares no pixel with the records.
    pub(super) fn misses(&self, rect: TargetRect) -> bool {
        !self.anywhere
            && !self
                .runs
                .iter()
                .any(|run| target_rects_overlap(run.reach, rect))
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
        self.runs.clear();
        self.oldest = 0;
        self.newest = 0;
        self.anywhere = false;
        self.after_shadow = false;
        self.shadows = None;
    }
}
