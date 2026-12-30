use cranpose_services::LocationStatus;

use super::reading;

#[test]
fn android_location_reading_validates_coordinates_and_optional_metrics() {
    let live = reading("45.2671\t19.8335\t12.0\t80.0\t90.0\t2.5\t1700000000000", 1);
    assert_eq!(live.status, LocationStatus::Live);
    let fix = live.live_fix().expect("valid fix");
    assert_eq!(fix.horizontal_accuracy_m, Some(12.0));
    assert_eq!(fix.altitude_m, Some(80.0));
    assert_eq!(fix.heading_deg, Some(90.0));
    assert_eq!(fix.speed_mps, Some(2.5));
    assert_eq!(fix.timestamp_ms, 1_700_000_000_000);

    let invalid = reading("NaN\t19.0\t\t\t\t\t0", 1);
    assert_eq!(invalid.status, LocationStatus::Acquiring);
    assert!(invalid.live_fix().is_none());

    let acquiring = reading("", 0);
    assert_eq!(acquiring.status, LocationStatus::Acquiring);
}
