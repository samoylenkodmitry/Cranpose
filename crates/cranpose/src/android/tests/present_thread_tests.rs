use super::uses_present_thread;
use crate::present_thread_setting::PresentThreadSetting;

fn uses_present_thread_as_set(value: Option<&str>, available_cores: usize) -> bool {
    uses_present_thread(PresentThreadSetting::parse(value), available_cores)
}

#[test]
fn a_phone_with_idle_cores_overlaps_by_default() {
    assert!(uses_present_thread_as_set(None, 8));
    assert!(uses_present_thread_as_set(None, 6));
}

#[test]
fn devices_with_fewer_than_four_cores_stay_synchronous() {
    assert!(!uses_present_thread_as_set(None, 3));
    assert!(!uses_present_thread_as_set(None, 2));
    assert!(!uses_present_thread_as_set(None, 1));
}

#[test]
fn the_override_wins_in_both_directions_on_any_core_count() {
    assert!(uses_present_thread_as_set(Some("1"), 4));
    assert!(uses_present_thread_as_set(Some("on"), 1));
    assert!(!uses_present_thread_as_set(Some("0"), 8));
    assert!(!uses_present_thread_as_set(Some(" off "), 8));
}

#[test]
fn an_unparsable_override_falls_back_to_the_core_default() {
    assert!(uses_present_thread_as_set(Some("maybe"), 8));
    assert!(uses_present_thread_as_set(Some(""), 4));
}

#[test]
fn four_cores_allow_ui_preparation_and_rendering_to_overlap() {
    assert!(uses_present_thread_as_set(None, 4));
}
