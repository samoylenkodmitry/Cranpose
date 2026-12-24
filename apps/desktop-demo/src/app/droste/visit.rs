// What a visit of the wall draws by lot: which picture each tile shows and
// whose hand painted it.

use cranpose_core::remember;

use super::{motifs::Motif, painter::speck, plan::Cell};
use crate::app::demo_random_u32;

// One of the two who painted the tiles. The same picture by the looser one has
// other lines and looks the other way.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Hand {
    Steady,
    Loose,
}

impl Hand {
    pub(super) const ALL: [Self; 2] = [Self::Steady, Self::Loose];
}

#[derive(Clone, Copy)]
pub(super) struct Visit {
    seed: u32,
    // The order in which the pictures follow each other on the wall.
    order: [Motif; Motif::ALL.len()],
}

#[expect(non_snake_case, reason = "named after Compose's remember functions")]
#[track_caller]
pub(super) fn rememberVisit() -> Visit {
    remember(|| Visit::new(demo_random_u32())).with(|visit| *visit)
}

impl Visit {
    fn new(seed: u32) -> Self {
        let mut place = 0;
        let mut lots = Motif::ALL.map(|motif| {
            place += 1;
            (speck(place, 0, seed), motif)
        });
        lots.sort_by(|(one, _), (other, _)| one.total_cmp(other));
        Self {
            seed,
            order: lots.map(|(_, motif)| motif),
        }
    }

    // What the tile at `cell` shows after `taps`. No two neighbours of a
    // wall that nobody tapped show the same picture.
    pub(super) fn shown(&self, cell: Cell, taps: u32) -> (Motif, Hand) {
        let along = cell.column.rem_euclid(1024) * 4 + cell.row.rem_euclid(1024) * 7;
        let place = usize::try_from(along).unwrap_or(0) + usize::try_from(taps).unwrap_or(0);
        let lot = speck(0, taps.cast_signed(), cell.seed() ^ self.seed);
        let hand = if lot < 0.5 { Hand::Steady } else { Hand::Loose };
        (self.order[place % self.order.len()], hand)
    }
}
