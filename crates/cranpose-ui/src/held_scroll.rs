// The part of a scroll that is too short to move the content.

use std::cell::Cell;

// A shorter scroll is a rounding error of its caller.
const LEAST_DELTA: f32 = 0.001;

// Where a scroll brings the content. The way to an end does not wait: no more
// comes.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ScrollGoal {
    Inside,
    End,
}

impl ScrollGoal {
    pub(crate) fn of(position: f32, (start, end): (f32, f32)) -> Self {
        if position <= start || position >= end {
            Self::End
        } else {
            Self::Inside
        }
    }
}

#[derive(Default)]
pub(crate) struct HeldScroll {
    delta: Cell<f32>,
    // Half a device pixel in layout pixels, from the first measure on.
    half_pixel: Cell<f32>,
}

impl HeldScroll {
    pub(crate) fn delta(&self) -> f32 {
        self.delta.get()
    }

    pub(crate) fn half_pixel(&self) -> f32 {
        self.half_pixel.get()
    }

    pub(crate) fn set_density(&self, density: f32) {
        self.half_pixel.set(0.5 / density);
    }

    // Whether content that has to go `distance` from where it stands moves
    // now. Up to half a device pixel waits for more, as in Compose, because
    // the content draws the picture that is there.
    pub(crate) fn moves(&self, distance: f32, goal: ScrollGoal) -> bool {
        let length = distance.abs();
        let seen = goal == ScrollGoal::End || length > self.half_pixel.get();
        let moves = length > LEAST_DELTA && seen;
        self.delta.set(if moves { 0.0 } else { distance });
        moves
    }

    // How far content that stands on whole device pixels goes of `distance`
    // now. The rest waits.
    pub(crate) fn whole_pixels(&self, distance: f32, goal: ScrollGoal) -> f32 {
        let pixel = 2.0 * self.half_pixel.get();
        let moved = if goal == ScrollGoal::End || pixel <= 0.0 {
            distance
        } else {
            (distance / pixel).round() * pixel
        };
        self.delta.set(distance - moved);
        moved
    }

    pub(crate) fn clear(&self) {
        self.delta.set(0.0);
    }

    // The rest of a scroll that ended.
    pub(crate) fn take_rest(&self) -> Option<f32> {
        Some(self.delta.take()).filter(|rest| rest.abs() > LEAST_DELTA)
    }
}
