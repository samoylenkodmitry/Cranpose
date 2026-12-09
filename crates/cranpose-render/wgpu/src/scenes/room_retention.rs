// When room that a burst of draws left in a frame's lists goes back.

// Lists give back the room a burst left in them once this many frames in a
// row used less than a quarter of it.
const ROOMY_FRAMES: u8 = 8;
// The bytes of room lists keep however little a frame uses.
const ROOM_KEPT: usize = 64 * 1024;

// The frames in a row that used less than a quarter of some lists' room: a
// list kept while frames go on, which no rest trims, would hold for good the
// room of the largest frame it ever carried.
#[derive(Default)]
pub(super) struct RoomRetention {
    roomy_frames: u8,
}

impl RoomRetention {
    // Counts a frame whose lists use `used` of the `kept` bytes of their
    // room: whether the room past their use goes back now, which it does
    // once eight frames in a row used less than a quarter of it and it
    // holds more than `ROOM_KEPT`.
    pub(super) fn settle(&mut self, (used, kept): (usize, usize)) -> bool {
        if kept <= ROOM_KEPT || kept <= used.saturating_mul(4) {
            self.roomy_frames = 0;
            return false;
        }
        self.roomy_frames += 1;
        if self.roomy_frames < ROOMY_FRAMES {
            return false;
        }
        self.roomy_frames = 0;
        true
    }

    // The frames in a row so far that used less than a quarter of the room.
    pub(super) fn roomy_frames(&self) -> u8 {
        self.roomy_frames
    }
}

// The bytes `list`'s items take, and the bytes of room it keeps.
pub(super) fn room<T>(list: &Vec<T>) -> (usize, usize) {
    let size = size_of::<T>();
    (list.len() * size, list.capacity() * size)
}
