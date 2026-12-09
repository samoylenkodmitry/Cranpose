// The recorders of the shadows a bank drew, kept cleared for the shadows of
// later frames.

use std::sync::Arc;

use cranpose_core::collections::growth_slack::GrowthSlack;
use cranpose_ui_graphics::ShapeRecorder;

use super::room_retention::{RoomRetention, room};

// The cleared recorders of earlier frames' shadows: as many as recent frames
// drew, the ones given back last at the end, where shadows take them. A
// burst of shadows fills the pool; once frames go on taking less than a
// quarter of its room, as `RoomRetention` judges it, the pool keeps only as
// many recorders as the most any of those frames gave back, the ones given
// back last.
#[derive(Default)]
pub(super) struct RecorderPool {
    recorders: Vec<Arc<ShapeRecorder>>,
    // The bytes the pooled recorders hold.
    bytes: usize,
    // The recorders and their bytes the frame gave back so far.
    given: (usize, usize),
    // The most recorders a frame gave back while the frames took less than
    // a quarter of the pool's room.
    peak: usize,
    retention: RoomRetention,
}

impl RecorderPool {
    // The cleared recorder given back last, or a new one.
    pub(super) fn take(&mut self) -> Arc<ShapeRecorder> {
        let Some(recorder) = self.recorders.pop() else {
            return Arc::default();
        };
        self.bytes -= recorder_bytes(&recorder);
        recorder
    }

    // Keeps `recorder`, cleared, when nothing else holds it, among at most
    // `limit` recorders: the ones given back first go to make room, so a
    // limit that fell keeps the recorders the latest frames grew.
    pub(super) fn give_back(&mut self, mut recorder: Arc<ShapeRecorder>, limit: usize) {
        if limit == 0 {
            return;
        }
        let Some(cleared) = Arc::get_mut(&mut recorder) else {
            return;
        };
        cleared.clear();
        let excess = (self.recorders.len() + 1).saturating_sub(limit);
        for dropped in self.recorders.drain(..excess) {
            self.bytes -= recorder_bytes(&dropped);
        }
        let bytes = recorder_bytes(&recorder);
        self.bytes += bytes;
        self.given = (self.given.0 + 1, self.given.1 + bytes);
        self.recorders.push(recorder);
    }

    // Ends a frame: once the frames that gave back recorders took less than
    // a quarter of the pool's room for long enough, the pool keeps as many
    // as the most one of them gave back.
    pub(super) fn settle(&mut self) {
        let (count, bytes) = std::mem::take(&mut self.given);
        if self.retention.settle((bytes, self.heap_bytes())) {
            let excess = self.recorders.len().saturating_sub(self.peak.max(count));
            for recorder in self.recorders.drain(..excess) {
                self.bytes -= recorder_bytes(&recorder);
            }
            self.recorders.trim_growth_slack();
            self.peak = 0;
        } else if self.retention.roomy_frames() <= 1 {
            self.peak = count;
        } else {
            self.peak = self.peak.max(count);
        }
    }

    // Lets every recorder go, at rest.
    pub(super) fn trim(&mut self) {
        self.recorders.clear();
        self.recorders.trim_growth_slack();
        self.bytes = 0;
    }

    // The bytes the pool and its recorders hold.
    pub(super) fn heap_bytes(&self) -> usize {
        room(&self.recorders).1 + self.bytes
    }
}

// The bytes `recorder` holds, the room it keeps once cleared included.
fn recorder_bytes(recorder: &Arc<ShapeRecorder>) -> usize {
    size_of::<ShapeRecorder>() + recorder.heap_bytes()
}
