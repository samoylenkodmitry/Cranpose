use super::{super::native_frame::NativeRedraw, DeviceLoss};
use crate::gpu_loss::MAX_RECOVERIES;

#[test]
fn native_redraw_outcome_reports_invalid_and_resets_only_on_present() {
    let mut loss = DeviceLoss::default();

    loss.note_native_redraw(NativeRedraw::Settled);
    assert!(!loss.signal.take_loss());

    // Separated losses with a native presentation between each survive past MAX_RECOVERIES.
    for round in 0..=MAX_RECOVERIES {
        loss.note_native_redraw(NativeRedraw::DeviceInvalid);
        assert!(
            loss.signal.take_loss(),
            "round {round}: DeviceInvalid must mark a pending loss"
        );
        assert!(
            loss.signal.begin_recovery(),
            "round {round}: recovery must succeed after a native window presented"
        );
        loss.note_native_redraw(NativeRedraw::Presented);
    }

    // Settled frames (unchanged, hidden, or skipped) must not reset the unpresented streak.
    for attempt in 1..=MAX_RECOVERIES {
        loss.note_native_redraw(NativeRedraw::DeviceInvalid);
        assert!(loss.signal.take_loss());
        assert!(
            loss.signal.begin_recovery(),
            "consecutive recovery {attempt} of {MAX_RECOVERIES} should succeed"
        );
        loss.note_native_redraw(NativeRedraw::Settled);
    }

    loss.note_native_redraw(NativeRedraw::DeviceInvalid);
    assert!(loss.signal.take_loss());
    assert!(
        !loss.signal.begin_recovery(),
        "loss {} without a presented native frame must exhaust recoveries",
        MAX_RECOVERIES + 1
    );
}
