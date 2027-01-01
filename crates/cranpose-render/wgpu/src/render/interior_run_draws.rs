#[cfg(test)]
use smallvec::SmallVec;

use super::{PlannedRunDraw, RunTier, ShapeTurns, run_draws::Instances};
use crate::run_store::{ArcTrig, RunDrawCall};

// Interiors of one tier differ in their pipelines by their turns alone.
struct Stretch {
    turns: ShapeTurns,
    start: u32,
    span: Option<PlannedRunDraw>,
}

// Yields the draw calls laying a batch's opaque interiors down front to back
// without buffering them in a `SmallVec`.
pub(crate) struct InteriorRunDraws<'a> {
    draws: std::iter::Rev<std::slice::Iter<'a, RunDrawCall>>,
    tier: Option<RunTier>,
    stretch: Option<Stretch>,
}

impl Iterator for InteriorRunDraws<'_> {
    type Item = PlannedRunDraw;

    fn next(&mut self) -> Option<Self::Item> {
        for draw in self.draws.by_ref() {
            if Some(draw.key.tier) != self.tier {
                continue;
            }
            let Some(key) = draw.key.interior() else {
                if let Some(emitted) = self.stretch.take().and_then(|open| open.span) {
                    return Some(emitted);
                }
                continue;
            };
            let emitted = if self
                .stretch
                .as_ref()
                .is_some_and(|open| open.turns != key.turns || open.start != draw.records.end)
            {
                self.stretch.take().and_then(|open| open.span)
            } else {
                None
            };
            let open = self.stretch.get_or_insert(Stretch {
                turns: key.turns,
                start: draw.records.end,
                span: None,
            });
            open.start = draw.records.start;
            if draw.occluders {
                match &mut open.span {
                    Some(PlannedRunDraw {
                        instances: Instances::Records(records),
                        ..
                    }) => records.start = draw.records.start,
                    _ => {
                        open.span = Some(PlannedRunDraw {
                            key,
                            band_class: draw.band_class,
                            indices: 0..cranpose_ui_graphics::strip_indices(1),
                            instances: Instances::Records(draw.records.clone()),
                            arc_trig: ArcTrig::Written,
                        });
                    }
                }
            }
            if let Some(emitted) = emitted {
                return Some(emitted);
            }
        }
        self.stretch.take().and_then(|open| open.span)
    }
}

// The draw calls laying a batch's opaque interiors down: last first, so
// they go down front to back, one call over each stretch of neighbouring
// draws that share the interior pipeline, cut to the span from the stretch's
// first draw holding an occluder to its last. The draws between ride along:
// the pipeline lays any record's exact interior down and skips the rest, so
// taking them costs a few vertices rather than a call, and it shades only a
// record's quad, the first two triangles of every band class's pattern.
pub(crate) fn iter_interior_run_draws(draws: &[RunDrawCall]) -> InteriorRunDraws<'_> {
    // A stored run drawn while an arena chunk stays open sits among the
    // chunk's draws, its records in tables of its own: its draws lay their
    // interiors with its batch and leave the chunk's stretches whole.
    InteriorRunDraws {
        tier: draws.first().map(|draw| draw.key.tier),
        draws: draws.iter().rev(),
        stretch: None,
    }
}

#[cfg(test)]
pub(crate) fn interior_run_draws(draws: &[RunDrawCall]) -> SmallVec<[PlannedRunDraw; 4]> {
    iter_interior_run_draws(draws).collect()
}
