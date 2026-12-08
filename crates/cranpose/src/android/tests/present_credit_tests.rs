use super::{DrainedPresent, RecoveryStep, step_drained_turn};
use crate::gpu_loss::{LossSignal, MAX_RECOVERIES};

#[test]
fn drained_old_device_presentation_does_not_clear_new_recovery_count() {
    let mut signal = LossSignal::default();
    let mut drill_notified = 0u32;

    signal.report_loss();
    assert_eq!(
        step_drained_turn(&mut signal, DrainedPresent::Presented, || {
            drill_notified += 1;
        }),
        RecoveryStep::Recover,
        "first recovery succeeds after crediting the old device's drained presentation"
    );
    assert_eq!(drill_notified, 1);

    for attempt in 2..=MAX_RECOVERIES {
        signal.report_loss();
        assert_eq!(
            step_drained_turn(&mut signal, DrainedPresent::None, || drill_notified += 1),
            RecoveryStep::Recover,
            "recovery {attempt} of {MAX_RECOVERIES} should proceed"
        );
    }

    signal.report_loss();
    assert_eq!(
        step_drained_turn(&mut signal, DrainedPresent::None, || drill_notified += 1),
        RecoveryStep::Exhausted,
        "loss {} without a post-recovery presentation must stop instead of being reset by the pre-recovery frame",
        MAX_RECOVERIES + 1
    );
    assert_eq!(drill_notified, 1);
}

#[test]
fn drained_presentation_clears_prior_unpresented_streak_before_loss() {
    let mut signal = LossSignal::default();
    for _ in 0..MAX_RECOVERIES {
        signal.report_loss();
        assert_eq!(
            step_drained_turn(&mut signal, DrainedPresent::None, || {}),
            RecoveryStep::Recover
        );
    }

    signal.report_loss();
    assert_eq!(
        step_drained_turn(&mut signal, DrainedPresent::Presented, || {}),
        RecoveryStep::Recover,
        "a drained frame from the device that just died proved that device worked"
    );

    signal.presented();
    for _ in 0..MAX_RECOVERIES {
        signal.report_loss();
        assert_eq!(
            step_drained_turn(&mut signal, DrainedPresent::None, || {}),
            RecoveryStep::Recover
        );
    }
    assert_eq!(
        step_drained_turn(&mut signal, DrainedPresent::None, || {}),
        RecoveryStep::Healthy
    );
}
