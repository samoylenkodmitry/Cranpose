// Where the viewer hangs in the endless picture: how many whole steps in,
// and how far along the next one.

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Depth {
    // The copy that fills the window or is about to leave it.
    pub level: i32,
    // From 0 up to 1.
    pub within: f32,
}

impl Depth {
    pub(super) fn at(steps: f32) -> Self {
        Self {
            level: 0,
            within: 0.0,
        }
        .moved(steps)
    }

    #[must_use]
    pub(super) fn moved(self, steps: f32) -> Self {
        let along = self.within + steps;
        let whole = along.floor();
        Self {
            level: self.level.saturating_add(cut(whole)),
            within: along - whole,
        }
    }
}

#[expect(clippy::cast_possible_truncation, reason = "a whole number of steps")]
fn cut(steps: f32) -> i32 {
    steps as i32
}
