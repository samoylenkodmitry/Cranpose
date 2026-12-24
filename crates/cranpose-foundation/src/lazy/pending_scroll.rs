// The scroll that a lazy list takes in with its next measure.

// The most that one measure takes in.
pub(super) const MAX_DELTA: f32 = 2000.0;

// A shorter scroll is a rounding error of its caller.
const LEAST_DELTA: f32 = 0.001;

#[derive(Default)]
pub(super) struct PendingScroll {
    delta: f32,
    // Half a device pixel in layout pixels, from the first measure on.
    half_pixel: f32,
}

impl PendingScroll {
    pub(super) fn delta(&self) -> f32 {
        self.delta
    }

    pub(super) fn half_pixel(&self) -> f32 {
        self.half_pixel
    }

    pub(super) fn set_density(&mut self, density: f32) {
        self.half_pixel = 0.5 / density;
    }

    // Adds a scroll by `delta`. Tells whether the list measures for it: up to
    // half a device pixel waits for more, as in Compose, because it draws the
    // picture that is there.
    pub(super) fn add(&mut self, delta: f32) -> bool {
        let before = self.delta;
        // A turn replaces a scroll that no measure has taken yet.
        let turns = self.is_seen() && before * delta < 0.0 && delta.abs() > LEAST_DELTA;
        let kept = if turns { 0.0 } else { before };
        self.delta = (kept + delta).clamp(-MAX_DELTA, MAX_DELTA);
        (self.delta - before).abs() > LEAST_DELTA && self.is_seen()
    }

    // Forgets a scroll that points the way of `delta`, past the edge of the
    // content. Tells whether the list measures for it.
    pub(super) fn stop_at_edge(&mut self, delta: f32) -> bool {
        let was_seen = self.is_seen();
        if self.delta * delta <= 0.0 {
            return false;
        }
        self.delta = 0.0;
        was_seen
    }

    pub(super) fn take(&mut self) -> f32 {
        std::mem::take(&mut self.delta)
    }

    // Whether a scroll waits that no measure was asked for.
    pub(super) fn waits(&self) -> bool {
        self.delta.abs() > LEAST_DELTA && !self.is_seen()
    }

    fn is_seen(&self) -> bool {
        self.delta.abs() > self.half_pixel.max(LEAST_DELTA)
    }
}
