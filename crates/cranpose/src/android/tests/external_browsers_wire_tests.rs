use cranpose_services::UriHandlerError;

use super::{
    ANDROID_OPEN_URI_OK, ANDROID_OPEN_URI_UNKNOWN_BROWSER, decode_browser_list, decode_open_result,
};

#[test]
fn decodes_browser_list_and_open_result_codes() {
    let payload =
        "com.android.chrome\tChrome\t1\norg.mozilla.firefox\tFirefox\t0\n\ninvalid_line\n";
    let browsers = decode_browser_list(payload);
    assert_eq!(browsers.len(), 2);
    assert_eq!(browsers[0].id, "com.android.chrome");
    assert_eq!(browsers[0].display_name, "Chrome");
    assert!(browsers[0].is_default);
    assert_eq!(browsers[1].id, "org.mozilla.firefox");
    assert!(!browsers[1].is_default);

    assert!(decode_open_result(ANDROID_OPEN_URI_OK, None).is_ok());
    assert!(matches!(
        decode_open_result(ANDROID_OPEN_URI_UNKNOWN_BROWSER, Some("org.missing")),
        Err(UriHandlerError::UnknownBrowser(ref id)) if id == "org.missing"
    ));
    assert!(matches!(
        decode_open_result(2, None),
        Err(UriHandlerError::OpenFailed(_))
    ));
}
