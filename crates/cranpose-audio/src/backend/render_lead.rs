// How far ahead of the context's clock a Web Audio stream renders. A page has
// no real-time callback on the thread that runs the composition. A frame that
// takes longer than the lead leaves a hole in the sound, and a longer lead
// delays every sound more. So the lead doubles at a hole and halves again
// once the page keeps up.

const SHORTEST_SECONDS: f64 = 0.1;
const LONGEST_SECONDS: f64 = 0.4;

// How long half the lead must have been enough before the lead halves.
const CALM_SECONDS: f64 = 5.0;

// The least time between the context's clock and the start of a block the
// stream schedules, so the block is not already late when the browser gets
// it. A context can move its clock in steps of 20 ms.
pub(super) const START_MARGIN_SECONDS: f64 = 0.03;

#[derive(Clone, Copy)]
pub(super) struct RenderLead {
    seconds: f64,
    // When half the lead was too short the last time, on the context's clock.
    strained_at: f64,
}

impl RenderLead {
    pub(super) const fn new() -> Self {
        Self {
            seconds: SHORTEST_SECONDS,
            strained_at: 0.0,
        }
    }

    pub(super) fn seconds(self) -> f64 {
        self.seconds
    }

    // The lead after the page left a hole in the sound at `now`.
    pub(super) fn after_hole(self, now: f64) -> Self {
        Self {
            seconds: (self.seconds * 2.0).min(LONGEST_SECONDS),
            strained_at: now,
        }
    }

    // The lead after the page came back at `now` to `left` seconds of sound
    // that still had to play.
    pub(super) fn after_wait(self, left: f64, now: f64) -> Self {
        let half = self.seconds * 0.5;
        if left < half + START_MARGIN_SECONDS {
            Self {
                strained_at: now,
                ..self
            }
        } else if half >= SHORTEST_SECONDS && now - self.strained_at >= CALM_SECONDS {
            Self {
                seconds: half,
                strained_at: now,
            }
        } else {
            self
        }
    }
}
