//! The Performance tab names the subjects that ran with an accessibility
//! service bound, in a start whose launches did not all run alike.

use std::{collections::BTreeMap, rc::Rc};

use cranpose_testing::ComposeTestRule;
use cranpose_ui::Size;
use desktop_app::app::performance_dashboard::{FrameSource, PerfIndex, PerformanceDashboard};

const TITLE: &str = "An accessibility service was bound for some subjects only";

// A night whose release ran with the service bound in one start of
// `gauntlet`, and a comparison of frameworks in which it died on the way.
const INDEX: &str = r#"{"runs": [
 {"file": "runs/n.json", "kind": "nightly", "started_at": "2026-12-24T01:30:00+00:00",
  "device": "EVR-AL00", "main": "bbbbbbbbb222", "release": "v0.32.0",
  "protocol": {"run_s": 10, "starts": ["first", "second"]},
  "subjects": [{"name": "cranpose-release", "label": "v0.32.0"}, {"name": "cranpose", "label": "bbbbbbbbb"}],
  "scenarios": {
   "gauntlet": {"legs": 4, "starts": {
    "first": {"summary": {"cranpose-release": {"fps": 60.0}, "cranpose": {"fps": 60.0}},
              "accessibility": {"cranpose-release": "bound", "cranpose": "unbound"}}}},
   "feed": {"legs": 4, "starts": {
    "first": {"summary": {"cranpose-release": {"fps": 60.0}, "cranpose": {"fps": 60.0}}}}}}},
 {"file": "runs/f.json", "kind": "frameworks", "started_at": "2026-12-24T02:30:00+00:00",
  "device": "MiTV-AYFR0", "main": "bbbbbbbbb222",
  "protocol": {"run_s": 10, "starts": ["first", "second"]},
  "subjects": [{"name": "compose", "label": "Compose"}, {"name": "cranpose", "label": "Cranpose"}],
  "scenarios": {"wall": {"legs": 4, "starts": {
    "first": {"summary": {"compose": {"fps": 60.0}, "cranpose": {"fps": 60.0}},
              "accessibility": {"compose": "unbound", "cranpose": "both"}}}}}}
]}"#;

fn labels(index: &str) -> Vec<String> {
    let index = Rc::new(PerfIndex::parse(index).expect("the fixture parses"));
    let mut rule = ComposeTestRule::new();
    rule.set_content(move || {
        PerformanceDashboard(
            Rc::clone(&index),
            None,
            FrameSource::Files(Rc::new(BTreeMap::new())),
        );
    })
    .expect("the dashboard composes");
    rule.placed_semantics(Size::new(1100.0, 1800.0))
        .expect("the dashboard lays out")
        .expect("the dashboard places something")
        .flatten()
        .into_iter()
        .filter_map(|node| node.label.clone())
        .collect()
}

#[test]
fn a_card_names_the_subjects_that_ran_with_an_accessibility_service_bound_where_not_all_did() {
    let shown = labels(INDEX);
    let count = |text: &str| shown.iter().filter(|label| *label == text).count();
    assert_eq!(
        count(TITLE),
        2,
        "on the night's card and on the frameworks': {shown:?}"
    );
    for line in [
        "• gauntlet, v0.32.0: bound",
        "• gauntlet, bbbbbbbbb: not bound",
        "• wall, Compose: not bound",
        "• wall, Cranpose: bound for a part of its launches",
    ] {
        assert_eq!(count(line), 1, "{line}: {shown:?}");
    }
    assert_eq!(
        count("not alike, see below"),
        1,
        "only the scenario of the pair is marked in the table: {shown:?}"
    );
}

#[test]
fn a_run_whose_launches_all_ran_alike_says_nothing_of_accessibility() {
    let alike = INDEX
        .replace(
            r#""accessibility": {"cranpose-release": "bound", "cranpose": "unbound"}"#,
            r#""verdicts": {}"#,
        )
        .replace(
            r#""accessibility": {"compose": "unbound", "cranpose": "both"}"#,
            r#""verdicts": {}"#,
        );
    let shown = labels(&alike);
    assert!(
        shown
            .iter()
            .all(|label| label != TITLE && label != "not alike, see below"),
        "{shown:?}"
    );
}
