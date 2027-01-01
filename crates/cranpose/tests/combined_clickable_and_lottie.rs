//! End-to-end verification of `Modifier::combined_clickable` and looping `LottieAnimation`.

use std::{cell::Cell, rc::Rc};

use cranpose::prelude::{Box, BoxSpec, Modifier, Text, TextStyle, rememberMutableStateOf};
use cranpose_testing::create_headless_robot_test;

#[test]
fn combined_clickable_disambiguates_single_click_and_double_tap() {
    let clicks = Rc::new(Cell::new(0usize));
    let double_clicks = Rc::new(Cell::new(0usize));
    let clicks_cb = Rc::clone(&clicks);
    let double_cb = Rc::clone(&double_clicks);

    let mut robot = create_headless_robot_test(320, 200, move || {
        let menu_open = rememberMutableStateOf(|| false);
        let clicks_inner = Rc::clone(&clicks_cb);
        let double_inner = Rc::clone(&double_cb);
        Box(
            Modifier::empty().fill_max_size(),
            BoxSpec::new(),
            move || {
                let clicks_tap = Rc::clone(&clicks_inner);
                let double_tap = Rc::clone(&double_inner);
                Box(
                    Modifier::empty()
                        .size_points(160.0, 60.0)
                        .test_tag("bubble")
                        .combined_clickable(
                            move |_| {
                                clicks_tap.set(clicks_tap.get() + 1);
                                menu_open.set(true);
                            },
                            move |_| {
                                double_tap.set(double_tap.get() + 1);
                            },
                        ),
                    BoxSpec::new(),
                    move || {
                        Text("Message", Modifier::empty(), TextStyle::default());
                    },
                );
                if menu_open.get() {
                    Box(
                        Modifier::empty()
                            .fill_max_size()
                            .test_tag("action-menu")
                            .clickable(move |_| menu_open.set(false)),
                        BoxSpec::new(),
                        move || {
                            Text("Actions", Modifier::empty(), TextStyle::default());
                        },
                    );
                }
            },
        );
    });
    robot.wait_for_motion();

    let center = robot.find_by_tag("bubble").center().expect("bubble bounds");

    // Double-tap within 80 ms fires only on_double_click and never opens the single-tap menu.
    assert!(robot.click_at(center.x, center.y));
    robot.advance_time(80_000_000);
    assert!(robot.click_at(center.x, center.y));
    robot.wait_for_motion();

    assert_eq!(double_clicks.get(), 1);
    assert_eq!(clicks.get(), 0);
    assert!(
        !robot.find_by_tag("action-menu").exists(),
        "double-tap must not prematurely open the single-tap menu"
    );

    // A single tap waits for the double-tap timeout and then opens the menu.
    assert!(robot.find_by_tag("bubble").click());
    robot.wait_for_motion();

    assert_eq!(clicks.get(), 1);
    assert_eq!(double_clicks.get(), 1);
    robot.find_by_tag("action-menu").assert_exists();
}

#[cfg(feature = "lottie")]
#[test]
fn looping_lottie_animation_uses_perpetual_frames_and_finite_settles_under_wait_for_motion() {
    use cranpose::{
        LottieAnimation, LottieIterations, LottiePlaybackConfig, prelude::rememberLottieComposition,
    };

    const MINIMAL_LOTTIE: &str = r#"{
        "v": "5.7.4",
        "fr": 60,
        "ip": 0,
        "op": 6,
        "w": 100,
        "h": 100,
        "layers": [
            {
                "ty": 4,
                "ind": 1,
                "ip": 0,
                "op": 6,
                "ks": { "o": { "a": 0, "k": 100 }, "p": { "a": 0, "k": [50, 50] }, "s": { "a": 0, "k": [100, 100] } },
                "shapes": [
                    { "ty": "el", "p": { "a": 0, "k": [0, 0] }, "s": { "a": 0, "k": [40, 40] } },
                    { "ty": "fl", "c": { "a": 0, "k": [0.2, 0.6, 1.0, 1.0] }, "o": { "a": 0, "k": 100 } }
                ]
            }
        ]
    }"#;

    let mut looping_robot = create_headless_robot_test(200, 200, move || {
        let comp = rememberLottieComposition(MINIMAL_LOTTIE.as_bytes()).expect("valid lottie");
        LottieAnimation(
            comp,
            Modifier::empty()
                .size_points(120.0, 120.0)
                .test_tag("looping-sticker")
                .content_description("Looping sticker"),
            LottiePlaybackConfig::default(),
        );
    });
    looping_robot.wait_for_idle();
    assert!(
        !looping_robot.shell_mut().has_transient_frame_callbacks(),
        "Forever Lottie playback must use perpetual frame callbacks rather than transient ones"
    );
    looping_robot.find_by_tag("looping-sticker").assert_exists();

    let mut finite_robot = create_headless_robot_test(200, 200, move || {
        let comp = rememberLottieComposition(MINIMAL_LOTTIE.as_bytes()).expect("valid lottie");
        LottieAnimation(
            comp,
            Modifier::empty()
                .size_points(120.0, 120.0)
                .test_tag("finite-sticker"),
            LottiePlaybackConfig::default().with_iterations(LottieIterations::Finite(1)),
        );
    });
    finite_robot.wait_for_motion();
    finite_robot.find_by_tag("finite-sticker").assert_exists();
}
