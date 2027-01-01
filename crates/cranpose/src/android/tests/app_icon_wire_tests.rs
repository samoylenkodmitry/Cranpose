use cranpose_services::{AppIconError, AppIconOutcome};

use super::{decode_active_icon, decode_icon_list, decode_set_result};

#[test]
fn decodes_available_and_active_icon_strings() {
    assert_eq!(decode_icon_list(""), Vec::<String>::new());
    assert_eq!(
        decode_icon_list("Aurora\n Midnight \n\nSunset"),
        vec!["Aurora", "Midnight", "Sunset"]
    );
    assert_eq!(decode_active_icon(""), None);
    assert_eq!(decode_active_icon("  "), None);
    assert_eq!(decode_active_icon("Midnight"), Some("Midnight".into()));
}

#[test]
fn decodes_android_set_icon_status_codes() {
    assert_eq!(
        decode_set_result(0, Some("Aurora")),
        Ok(AppIconOutcome::Applied)
    );
    assert_eq!(
        decode_set_result(1, Some("Missing")),
        Err(AppIconError::UnknownIcon("Missing".into()))
    );
    assert_eq!(decode_set_result(2, None), Err(AppIconError::Unsupported));
    assert!(matches!(
        decode_set_result(3, Some("Aurora")),
        Err(AppIconError::Failed(_))
    ));
}
