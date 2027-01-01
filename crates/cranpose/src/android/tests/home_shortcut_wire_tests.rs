use cranpose_services::{HomeShortcutError, HomeShortcutOutcome};

use super::decode_pin_result;

#[test]
fn decodes_all_android_shortcut_result_codes() {
    assert_eq!(decode_pin_result(0), Ok(HomeShortcutOutcome::Pinned));
    assert_eq!(
        decode_pin_result(1),
        Ok(HomeShortcutOutcome::PendingConfirmation)
    );
    assert_eq!(decode_pin_result(2), Err(HomeShortcutError::Unsupported));
    assert!(matches!(
        decode_pin_result(3),
        Err(HomeShortcutError::Failed(_))
    ));
}
