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
fn shared_shader_source_counts_once_per_frame_and_paces_distinct_compiles() {
    let mut budget = FillBudget::default();
    budget.set_limit(Some(limit(2)));

    assert_eq!(budget.compile_deferral(101, 20_000), None);
    budget.note_compiling(101, 20_000);
    // Repeating the same shader source reports InFlight without taking slot 2.
    assert_eq!(
        budget.compile_deferral(101, 20_000),
        Some(CompileDeferral::InFlight)
    );
    // A second distinct shader fits slot 2; a third waits InFlight.
    assert_eq!(budget.compile_deferral(202, 20_000), None);
    budget.note_compiling(202, 20_000);
    assert_eq!(
        budget.compile_deferral(303, 20_000),
        Some(CompileDeferral::InFlight)
    );
    budget.end_frame();

    // After fills saturate the span, unready compiles wait Held with a due time.
    budget.spend(1_200_000);
    assert_eq!(
        budget.compile_deferral(404, 20_000),
        Some(CompileDeferral::Held)
    );
    budget.end_frame();
    assert!(budget.due().is_some());
}
