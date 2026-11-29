use super::*;

#[test]
fn interactive_quit_requests_clean_exit_and_cancels_direct_terminate() {
    let mut requested = false;
    let reply = termination_reply(None, || requested = true);
    assert_eq!(reply, NSApplicationTerminateReply::TerminateCancel);
    assert!(requested);

    let plain_event = test_quit_apple_event();
    assert_eq!(quit_reason_of(&plain_event), None);
    let mut plain_requested = false;
    let plain_reply = termination_reply(quit_reason_of(&plain_event), || plain_requested = true);
    assert_eq!(plain_reply, NSApplicationTerminateReply::TerminateCancel);
    assert!(plain_requested);
}

#[test]
fn logout_restart_and_shutdown_apple_events_terminate_now() {
    let reasons = [
        KAE_QUIT_ALL,
        KAE_LOG_OUT,
        KAE_REALLY_LOG_OUT,
        KAE_RESTART,
        KAE_SHUT_DOWN,
        KAE_SHOW_RESTART_DIALOG,
        KAE_SHOW_SHUTDOWN_DIALOG,
    ];
    for reason in reasons {
        let attr_event = test_quit_apple_event();
        set_test_quit_reason_attribute(&attr_event, reason);
        assert_eq!(quit_reason_of(&attr_event), Some(reason));

        let mut cancelled_for_clean_exit = false;
        let reply = termination_reply(quit_reason_of(&attr_event), || {
            cancelled_for_clean_exit = true;
        });
        assert_eq!(reply, NSApplicationTerminateReply::TerminateNow);
        assert!(!cancelled_for_clean_exit);
    }

    let param_event = test_quit_apple_event();
    set_test_quit_reason_param_type(&param_event, KAE_LOG_OUT);
    assert_eq!(quit_reason_of(&param_event), Some(KAE_LOG_OUT));
    let mut requested = false;
    assert_eq!(
        termination_reply(quit_reason_of(&param_event), || requested = true),
        NSApplicationTerminateReply::TerminateNow
    );
    assert!(!requested);
}

#[test]
fn unknown_quit_reason_still_uses_clean_exit() {
    let other_reason = u32::from_be_bytes(*b"user");
    let event = test_quit_apple_event();
    set_test_quit_reason_attribute(&event, other_reason);
    assert_eq!(quit_reason_of(&event), Some(other_reason));

    let mut requested = false;
    let reply = termination_reply(quit_reason_of(&event), || requested = true);
    assert_eq!(reply, NSApplicationTerminateReply::TerminateCancel);
    assert!(requested);
}
