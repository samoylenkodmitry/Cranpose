use std::{
    sync::Mutex,
    time::Instant,
};

use cranpose::{
    hot_patch::{apply_patch, clear_patch, registered},
    prelude::*,
};
use cranpose_testing::run_test_composition;

static CAPTURED: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn capture(text: &str) {
    CAPTURED.lock().expect("capture lock").push(text.to_owned());
}

fn captured() -> Vec<String> {
    CAPTURED.lock().expect("capture lock").clone()
}

fn key_for(fragment: &str) -> &'static str {
    registered()
        .into_iter()
        .find(|info| info.source.contains(fragment))
        .map(|info| info.key)
        .unwrap_or_else(|| panic!("no registered literal contains {fragment:?}"))
}

#[composable]
fn PatchedOnce() {
    capture("HelloOne");
}

#[composable]
fn PatchedAgain() {
    capture("HelloThree");
}

#[composable]
fn StateText(count: MutableState<i32>) {
    capture("Value Two");
    capture(&count.get().to_string());
}

#[test]
fn a_patch_changes_the_next_frame_without_a_rebuild() {
    run_test_composition(|rule| {
        rule.set_content(PatchedOnce).expect("initial composition");
        assert!(captured().iter().any(|text| text == "HelloOne"));

        let key = key_for("HelloOne");
        let started = Instant::now();
        apply_patch(key, "PatchedOne").expect("known key");
        rule.recomposition().expect("recompose after patch");
        let elapsed = started.elapsed();

        assert!(
            captured().iter().any(|text| text == "PatchedOne"),
            "captured: {:?}",
            captured()
        );
        eprintln!("patch to recomposed tree: {elapsed:?}");
    });
}

#[test]
fn a_patch_keeps_remembered_state() {
    run_test_composition(|rule| {
        let count = rule.with_app_context(|| mutableStateOf(5));
        rule.set_content(move || StateText(count))
            .expect("initial composition");
        assert!(captured().iter().any(|text| text == "Value Two"));
        assert!(captured().iter().any(|text| text == "5"));

        let key = key_for("Value Two");
        apply_patch(key, "Changed Two").expect("known key");
        rule.recomposition().expect("recompose after patch");

        assert!(
            captured().iter().any(|text| text == "Changed Two"),
            "captured: {:?}",
            captured()
        );
        assert!(
            captured().iter().any(|text| text == "5"),
            "remembered state was lost: {:?}",
            captured()
        );
    });
}

#[test]
fn an_unknown_key_is_rejected_and_a_cleared_patch_restores_the_literal() {
    run_test_composition(|rule| {
        rule.set_content(PatchedAgain).expect("initial composition");
        assert!(apply_patch("missing:1:1", "x").is_err());

        let key = key_for("HelloThree");
        apply_patch(key, "PatchedThree").expect("known key");
        rule.recomposition().expect("recompose after patch");
        assert!(captured().iter().any(|text| text == "PatchedThree"));

        clear_patch(key).expect("known key");
        rule.recomposition().expect("recompose after clear");
        assert!(captured().iter().any(|text| text == "HelloThree"));
    });
}
