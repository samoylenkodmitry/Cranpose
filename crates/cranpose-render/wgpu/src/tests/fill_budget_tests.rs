use super::*;

fn limit(fills: u32) -> FreshFillLimit {
    FreshFillLimit {
        fills: NonZeroU32::new(fills).unwrap(),
        span: Duration::from_secs(2),
        idle_bytes: 0,
    }
}

#[test]
fn large_surface_fill_weights_slots_and_blocks_starvation() {
    let mut budget = FillBudget::default();
    budget.set_limit(Some(limit(3)));

    // A small key takes 1 slot, leaving 2 slots free.
    assert_eq!(budget.deferral(24_000), None);
    budget.spend(24_000);
    // A full-board surface (1.2M px -> 3 slots) waits for the next span,
    // and sets waiting_for_span so smaller layers behind it do not steal slots.
    assert_eq!(budget.deferral(1_200_000), Some(Deferral::Held));
    assert_eq!(budget.deferral(24_000), Some(Deferral::Held));
    budget.end_frame();
    assert!(budget.due().is_some());
}

#[test]
fn compiles_pace_across_frames_within_span_without_blocking_own_fill() {
    let mut budget = FillBudget::default();
    budget.set_limit(Some(limit(2)));

    assert_eq!(budget.compile_deferral(20_000), None);
    budget.note_compiling(20_000);
    // A second distinct compile fits slot 2; a third waits Held for the span.
    assert_eq!(budget.compile_deferral(20_000), None);
    budget.note_compiling(20_000);
    assert_eq!(budget.compile_deferral(20_000), Some(Deferral::Held));
    budget.end_frame();
    assert!(budget.due().is_some());

    // On the next frame inside the same span, a new compile is still Held
    // (preventing consecutive-frame bursts of live shader compiles), while
    // an already-compiled shader can still fill its own offscreen pixels.
    assert_eq!(budget.compile_deferral(20_000), Some(Deferral::Held));
    assert_eq!(budget.deferral(20_000), None);
    budget.end_frame();
    assert!(budget.due().is_some());

    // After fresh fills saturate the span, unready compiles wait Held too.
    budget.spend(1_200_000);
    assert_eq!(budget.compile_deferral(20_000), Some(Deferral::Held));
    budget.end_frame();
    assert!(budget.due().is_some());
}

#[test]
fn disk_upload_holds_cold_compiles_for_span_without_blocking_fills() {
    let mut budget = FillBudget::default();
    budget.set_limit(Some(limit(4)));

    budget.note_disk_upload();
    assert_eq!(budget.compile_deferral(20_000), Some(Deferral::Held));
    assert_eq!(budget.deferral(20_000), None);
    budget.end_frame();
    assert!(budget.due().is_some());
}

#[test]
fn idle_gap_between_frames_does_not_collapse_pixel_budget() {
    let mut budget = FillBudget::default();
    budget.enable_prebuilt_budget();
    budget.begin_frame();
    budget.spend(25_000);
    budget.end_frame();

    #[expect(
        clippy::disallowed_methods,
        reason = "test waits past real idle-gap pace threshold"
    )]
    std::thread::sleep(PACE + Duration::from_millis(10));

    // A quick idle frame after pausing must keep the pixel budget intact, and
    // a new burst of 40 keys + backdrop must all be admitted on Frame 0.
    budget.begin_frame();
    budget.end_frame();

    budget.begin_frame();
    let mut planned = 0_u64;
    for px in std::iter::once(1_200_000_u64).chain(std::iter::repeat_n(24_000_u64, 40)) {
        assert!(
            budget.can_admit(0, planned, px),
            "expected full board admitted after idle gap at planned={planned}"
        );
        planned += px;
    }
    budget.end_frame();
}
