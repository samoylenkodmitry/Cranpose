use objc2::MainThreadMarker;
use objc2_quartz_core::CAFrameRateRange;

use super::{FramePacer, FrameRateMode, detached_pacer, frame_rate_range, screen_max_fps};

#[test]
fn frame_pacer_requests_display_maximum_when_active_and_resets_when_idle() {
    let pacer = match MainThreadMarker::new() {
        Some(mtm) => FramePacer::new(mtm, Box::new(|| {})),
        None => detached_pacer(),
    };
    let idle = CAFrameRateRange {
        minimum: 0.0,
        maximum: 0.0,
        preferred: 0.0,
    };
    let hz_120 = CAFrameRateRange {
        minimum: 120.0,
        maximum: 120.0,
        preferred: 120.0,
    };
    let hz_60 = CAFrameRateRange {
        minimum: 60.0,
        maximum: 60.0,
        preferred: 60.0,
    };
    assert!(pacer.link.isPaused(), "new frame pacer should start paused");
    assert_eq!(
        pacer.link.preferredFrameRateRange(),
        idle,
        "paused frame pacer should leave the default range"
    );

    if let Some(mtm) = MainThreadMarker::new() {
        let expected = frame_rate_range(screen_max_fps(None, mtm), FrameRateMode::DisplayMax);
        pacer.set_mode(None, mtm, FrameRateMode::DisplayMax);
        assert_eq!(
            pacer.link.preferredFrameRateRange(),
            expected,
            "active frame pacer should match the attached screen maximum"
        );
    }

    pacer.apply_mode(120.0, FrameRateMode::DisplayMax);
    assert!(
        !pacer.link.isPaused(),
        "active frame pacer should unpause its display link"
    );
    assert_eq!(
        pacer.link.preferredFrameRateRange(),
        hz_120,
        "120 Hz display should request a 120 Hz frame rate range"
    );

    pacer.apply_mode(60.0, FrameRateMode::DisplayMax);
    assert_eq!(
        pacer.link.preferredFrameRateRange(),
        hz_60,
        "60 Hz display should request a 60 Hz frame rate range"
    );

    pacer.apply_mode(0.0, FrameRateMode::DisplayMax);
    assert_eq!(
        pacer.link.preferredFrameRateRange(),
        hz_60,
        "non-positive screen rate should fall back to 60 Hz"
    );

    pacer.apply_mode(0.0, FrameRateMode::Idle);
    assert!(
        pacer.link.isPaused(),
        "idle frame pacer should pause its display link"
    );
    assert_eq!(
        pacer.link.preferredFrameRateRange(),
        idle,
        "idle frame pacer should restore the default frame rate range"
    );
    pacer.invalidate();
}
