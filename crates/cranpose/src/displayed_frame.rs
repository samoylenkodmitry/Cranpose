//! What the display says about a frame that it showed.

// Presents remembered while their display times are awaited; the display
// reports a frame a few presents after it.
pub(crate) const PRESENT_LOG: usize = 16;

// What the GPU after the present and the compositor after its latch take
// together tells whether the compositor held the frame for a period: never up to
// the first, always from the second. In between both happen. On a Galaxy Tab S7+
// they took 17 to 30 ms without a frame held and 35 to 42 with one, on the Mi TV
// Stick up to 43 ms and from 48 ms on.
const NEVER_HELD_NS: i64 = 36_000_000;
const ALWAYS_HELD_NS: i64 = 44_000_000;

/// Recent presents by id, to count how many followed a frame into the
/// queue before the display showed it.
#[derive(Default)]
pub(crate) struct PresentLog {
    presents: std::collections::VecDeque<(u32, i64)>,
}

impl PresentLog {
    pub(crate) fn record(&mut self, id: u32, present_returned_ns: i64) {
        if self.presents.len() == PRESENT_LOG {
            self.presents.pop_front();
        }
        self.presents.push_back((id, present_returned_ns));
    }

    /// What present `id`, shown at `shown_ns`, says about the queue, or
    /// `None` once `id` is forgotten. The display reports frames in order,
    /// so `id` and every present before it are dropped.
    pub(crate) fn shown(&mut self, id: u32, shown_ns: i64) -> Option<ShownPresent> {
        let position = self
            .presents
            .iter()
            .position(|(present, _)| *present == id)?;
        let present_returned_ns = self.presents[position].1;
        let behind = self.presents.iter().skip(position + 1);
        let queued_behind = behind
            .take_while(|(_, presented_ns)| *presented_ns < shown_ns)
            .count();
        self.presents.drain(..=position);
        Some(ShownPresent {
            queued_behind,
            present_returned_ns,
        })
    }
}

/// A shown present: how many later presents were queued behind it then, and
/// when it returned itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ShownPresent {
    pub(crate) queued_behind: usize,
    pub(crate) present_returned_ns: i64,
}

/// A frame that reached the screen at `shown_ns`, on the monotonic clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DisplayedFrame {
    pub(crate) shown_ns: i64,
    pub(crate) present: ShownPresent,
    /// How long before the compositor took the frame its GPU work ended;
    /// below zero when it ended after. The display says it for every frame
    /// whose time on the screen it says.
    pub(crate) margin_ns: i64,
}

impl DisplayedFrame {
    // How long after the present returned the GPU was done with the frame.
    pub(crate) fn gpu_ns(&self) -> i64 {
        self.shown_ns - self.margin_ns - self.present.present_returned_ns
    }

    // How much later the frame could have been without a refresh lost: its
    // margin, and a period for each frame that the compositor holds between
    // its latch and the display. The time from the present to the display less
    // the margin tells those from `held_from_ns` on.
    fn spare_ns(&self, held_from_ns: i64, vsync_period_ns: i64) -> i64 {
        let over_ns = (self.gpu_ns() - held_from_ns).max(0);
        let held = (over_ns + vsync_period_ns - 1)
            .checked_div(vsync_period_ns)
            .unwrap_or(0);
        self.margin_ns + held * vsync_period_ns
    }

    // The least and the most that it can be.
    pub(crate) fn least_spare_ns(&self, vsync_period_ns: i64) -> i64 {
        self.spare_ns(ALWAYS_HELD_NS, vsync_period_ns)
    }

    pub(crate) fn most_spare_ns(&self, vsync_period_ns: i64) -> i64 {
        self.spare_ns(NEVER_HELD_NS, vsync_period_ns)
    }
}
