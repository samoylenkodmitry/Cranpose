use super::pass_segment::PassSegments;

/// Changes between flat and turned segments a pass takes before its shapes
/// draw with the pipeline that tells them apart per record: below it, a draw
/// per change costs less than the flag test every fragment pays there.
const MIXED_TURN_CHANGES: usize = 8;

/// Whether the flat and turned segments of a pass alternate at least
/// `MIXED_TURN_CHANGES` times, as a grid of cells tilted by turns does when
/// some cells are not tilted.
pub(super) fn turns_mixed(segments: PassSegments<'_>) -> bool {
    let mut changes = 0usize;
    let mut prev: Option<bool> = None;
    for segment in segments.iter() {
        let identity = segment.transform.is_identity();
        if prev.is_some_and(|last| last != identity) {
            changes += 1;
            if changes >= MIXED_TURN_CHANGES {
                return true;
            }
        }
        prev = Some(identity);
    }
    false
}
