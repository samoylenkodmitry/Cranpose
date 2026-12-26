use std::sync::Arc;

use cranpose_core::collections::map::HashMap;
use cranpose_render_common::graph::DrawCommandId;
use cranpose_ui_graphics::ShapeRecorder;

use super::{RunStore, STORES_RUNS, TableUpdate, fills_tables};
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

// The recordings of runs that fill tables of their own, drawn from the frame
// arena and not stored, by command. Such a run is stored once
// the next frame draws the recording it drew or one that changed little of
// its tables; a run whose recording changes most of its tables frame after
// frame (an animated sparkline) stays in the arena and needs no `Store`
// pipeline, comparing its recordings only on the frames that probe a
// volatile run again.
#[derive(Default)]
pub(super) struct Candidates {
    entries: HashMap<DrawCommandId, Seen>,
}

impl Candidates {
    pub(super) fn is_settled(&self, command: DrawCommandId, run: &RunDraw, frame: u64) -> bool {
        self.entries.get(&command).is_some_and(|seen| {
            Arc::ptr_eq(&seen.recording, &run.recorder)
                || (!seen.volatile(frame) && changes_little(&seen.recording, run))
        })
    }

    pub(super) fn note(&mut self, command: DrawCommandId, run: &RunDraw, frame: u64) {
        self.entries
            .entry(command)
            .and_modify(|seen| seen.note_arena(run, frame))
            .or_insert_with(|| Seen::of(run, frame));
    }

    pub(super) fn remove(&mut self, command: DrawCommandId) {
        self.entries.remove(&command);
    }

    pub(super) fn prune(&mut self, frame: u64) {
        if !self.entries.is_empty() {
            self.entries
                .retain(|_, seen| frame.saturating_sub(seen.frame) <= 1);
        }
    }
}

fn changes_little(previous: &ShapeRecorder, run: &RunDraw) -> bool {
    let (previous, tables) = (previous.tables(), run.tables());
    let update = TableUpdate {
        previous,
        tables,
        painted_stops: tables.stops(),
        stops_changed: previous.stops() != tables.stops(),
    };
    matches!(update.measured_change(), TablesChange::Little)
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "run admission, decided by the recordings a run drew, in seen"
)]
impl RunStore {
    #[inline]
    pub(crate) fn is_stored(&self, run: &RunDraw) -> bool {
        STORES_RUNS && self.mode.storage && fills_tables(run) && self.is_settled(run)
    }

    // Out of the callers' way: few runs hold enough for tables of their own.
    #[inline(never)]
    fn is_settled(&self, run: &RunDraw) -> bool {
        run.command()
            .is_some_and(|command| match self.stored.get(&command) {
                Some(stored) => !stored.seen.volatile(self.frame),
                None => self.candidates.is_settled(command, run, self.frame),
            })
    }

    // Notes the recording of `run`, which draws from the arena though it holds
    // enough for tables of its own: a stored run goes back to its tables once a frame leaves its recording as it was; a
    // run not yet stored becomes a candidate that is stored once it settles.
    pub(super) fn note_arena_run(&mut self, run: &RunDraw) {
        let Some(command) = run.command() else { return };
        if let Some(stored) = self.stored.get_mut(&command) {
            stored.seen.note_arena(run, self.frame);
            stored.last_used_frame = self.frame;
        } else {
            self.candidates.note(command, run, self.frame);
        }
    }
}
