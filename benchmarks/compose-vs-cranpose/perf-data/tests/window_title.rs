use std::process::Command;

use perf_data::{Launch, Scenario, query_title, window_title};

const CHILD_ENV: &str = "PERF_DATA_TITLE_TEST_CHILD";

#[test]
fn launch_formats_window_and_page_titles_for_every_layout() {
    if std::env::var_os(CHILD_ENV).is_some() {
        let launch = Launch::from_env();
        println!("{}", launch.window_title("GPUI"));
        return;
    }

    let exe = std::env::current_exe().expect("test binary path");
    for (scenario, tier, expected) in [
        ("gauntlet", "16", "GPUI · Gauntlet · tier 16"),
        ("wall", "20", "GPUI · Still wall · tier 20"),
        ("patchwork", "17", "GPUI · Patchwork · tier 17"),
    ] {
        let output = Command::new(&exe)
            .arg("--exact")
            .arg("launch_formats_window_and_page_titles_for_every_layout")
            .arg("--nocapture")
            .env(CHILD_ENV, "1")
            .env("PERF_SCENARIO", scenario)
            .env("PERF_TIER", tier)
            .env_remove("PERF_TITLE")
            .output()
            .expect("spawn child without PERF_TITLE");
        assert!(output.status.success());
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            stdout.lines().any(|line| line == expected),
            "expected {expected:?} in stdout:\n{stdout}"
        );
    }

    let override_title = "Cranpose release · Gauntlet · tier 16";
    let output = Command::new(&exe)
        .arg("--exact")
        .arg("launch_formats_window_and_page_titles_for_every_layout")
        .arg("--nocapture")
        .env(CHILD_ENV, "1")
        .env("PERF_SCENARIO", "gauntlet")
        .env("PERF_TIER", "16")
        .env("PERF_TITLE", override_title)
        .output()
        .expect("spawn child with PERF_TITLE");
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.lines().any(|line| line == override_title),
        "expected {override_title:?} in stdout:\n{stdout}"
    );

    let launch = Launch {
        tier: 20,
        freeze: 0,
        scenario: Scenario::Wall,
    };
    assert_eq!(
        launch.page_title(
            "Cranpose",
            "?tier=20&scenario=wall&title=Cranpose%20%C2%B7%20Still%20wall%20%C2%B7%20tier%2020"
        ),
        "Cranpose · Still wall · tier 20"
    );
    assert_eq!(
        launch.page_title("Slint", "?tier=20&scenario=wall"),
        "Slint · Still wall · tier 20"
    );
    assert_eq!(
        query_title("?tier=16&title=Cranpose+release+%C2%B7+Gauntlet+%C2%B7+tier+16"),
        Some("Cranpose release · Gauntlet · tier 16".to_owned())
    );
    assert_eq!(query_title("?tier=16&title="), None);
    assert_eq!(query_title("?tier=16"), None);
    assert_eq!(
        window_title("Cranpose", "Still wall", 20),
        std::env::var("PERF_TITLE")
            .ok()
            .filter(|title| !title.is_empty())
            .unwrap_or_else(|| "Cranpose · Still wall · tier 20".to_owned())
    );
}
