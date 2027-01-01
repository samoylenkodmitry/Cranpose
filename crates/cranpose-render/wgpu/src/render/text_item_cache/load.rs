const MIN_ENTRY_TRIM: usize = 512;
const MIN_PLAIN_TRIM: usize = 8192;
const MIN_EXACT_TRIM: usize = 2048;

// How much of each list some texts take.
#[derive(Clone, Copy, Default)]
pub(super) struct Load {
    pub(super) entries: usize,
    pub(super) plain: usize,
    pub(super) exact_plain: usize,
    pub(super) exact_turned: usize,
}

impl Load {
    pub(super) fn add(&mut self, other: Self) {
        self.entries += other.entries;
        self.plain += other.plain;
        self.exact_plain += other.exact_plain;
        self.exact_turned += other.exact_turned;
    }

    pub(super) fn texts_fit(self, room: Self) -> bool {
        self.entries <= room.entries && self.plain <= room.plain
    }

    // Whether the quads that were cut or turned for one place of a text fit.
    pub(super) fn places_fit(self, room: Self) -> bool {
        self.exact_plain <= room.exact_plain && self.exact_turned <= room.exact_turned
    }

    // What the lists may hold when the busiest recent frame drew `self`: twice
    // as much, as many texts leave the screen and come back within a second.
    pub(super) fn limit(self) -> Self {
        let limit = |peak: usize, least: usize| peak.saturating_mul(2).max(least);
        Self {
            entries: limit(self.entries, MIN_ENTRY_TRIM),
            plain: limit(self.plain, MIN_PLAIN_TRIM),
            exact_plain: limit(self.exact_plain, MIN_EXACT_TRIM),
            exact_turned: limit(self.exact_turned, MIN_EXACT_TRIM),
        }
    }

    // What stays of lists that passed this limit: a fifth less, so that the
    // lists close their gaps once in many frames. Of the quads for one place
    // half stays, as each text at the edge of a clip writes new ones.
    pub(super) fn kept(self) -> Self {
        let kept = |limit: usize| limit - limit / 5;
        Self {
            entries: kept(self.entries),
            plain: kept(self.plain),
            exact_plain: self.exact_plain / 2,
            exact_turned: self.exact_turned / 2,
        }
    }
}
