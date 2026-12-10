use std::sync::Arc;

use cranpose_ui_graphics::ShapeRecorder;

use crate::scene::RunDraw;

// A stored run whose recording changed most of its tables in this many
// frames in a row draws from the frame arena: its tables would take most of
// the recording each frame anyway, and in the arena it shares a draw with
// its neighbours.
const VOLATILE_CHANGES: u32 = 2;
// A run in the arena draws from its tables again every this many frames, so
// the bytes its update writes there tell again whether most of it changes.
const VOLATILE_PROBE: u32 = 32;

// How much of a stored run's tables the recording a frame drew changed.
#[derive(Clone, Copy)]
pub(super) enum TablesChange {
    // Most of them: the update wrote at least half of their bytes, or the
    // run drew a new recording from the arena.
    Most,
    // Less than that.
    Little,
}

// The recording a stored run's command drew last, from its tables or from
// the arena, the frame it drew it in and the frames in a row its recording
// changed.
pub(super) struct Seen {
    recording: Arc<ShapeRecorder>,
    frame: u64,
    changes: u32,
}

impl Seen {
    pub(super) fn of(run: &RunDraw, frame: u64) -> Self {
        Self {
            recording: Arc::clone(&run.recorder),
            frame,
            changes: 0,
        }
    }

    // Notes the recording `run` draws from its tables in `frame`, once a
    // frame, and how much of its tables that recording changed.
    pub(super) fn note(&mut self, run: &RunDraw, frame: u64, change: TablesChange) {
        if self.frame == frame {
            return;
        }
        self.changes = match (change, self.frame + 1 == frame) {
            (TablesChange::Little, _) => 0,
            (TablesChange::Most, true) => self.changes.saturating_add(1),
            (TablesChange::Most, false) => 1,
        };
        if !Arc::ptr_eq(&self.recording, &run.recorder) {
            self.recording = Arc::clone(&run.recorder);
        }
        self.frame = frame;
    }

    // Notes the recording `run` draws from the arena in `frame`: a new
    // recording counts as one that changed most of its tables.
    pub(super) fn note_arena(&mut self, run: &RunDraw, frame: u64) {
        let change = if Arc::ptr_eq(&self.recording, &run.recorder) {
            TablesChange::Little
        } else {
            TablesChange::Most
        };
        self.note(run, frame, change);
    }

    // Whether the run draws from the arena in `frame`: its recording changed
    // most of its tables in each of the frames up to the last one, and the
    // frame is not one that measures that again.
    pub(super) fn volatile(&self, frame: u64) -> bool {
        self.changes >= VOLATILE_CHANGES
            && self.frame + 1 >= frame
            && !self.changes.is_multiple_of(VOLATILE_PROBE)
    }
}
