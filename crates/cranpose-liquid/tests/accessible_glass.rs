// The faces of glass for a person who asked the system for less transparency or
// for more contrast. A glass shows its tint while its pipelines compile, which
// is how these tests read it.

use cranpose_core::CompositionLocalProvider;
use cranpose_liquid::prelude::*;
use cranpose_services::{
    AccessibilityOptions, local_accessibility_options, set_platform_accessibility_options,
};
use cranpose_testing::{
    create_headless_robot_test,
    robot::{RobotTestRule, TestRenderer},
};
use cranpose_ui::{Column, ColumnSpec, Modifier, Size};
use cranpose_ui_graphics::Color;

use crate::reader::boxes;

// The system blue of iOS 27.
fn accent(scheme: SchemeMode) -> Color {
    if scheme == SchemeMode::Dark {
        Color::from_rgb_u8(0, 145, 255)
    } else {
        Color::from_rgb_u8(0, 136, 255)
    }
}

struct Faces {
    plain: Color,
    prominent: Color,
    lens: Color,
}

// The tints of a glass button, a prominent one and a lens, with the opacity in
// them.
fn faces(scheme: SchemeMode, options: AccessibilityOptions) -> Faces {
    let mut robot = create_headless_robot_test(400, 200, move || {
        CompositionLocalProvider(
            [local_accessibility_options().provides(options)],
            move || {
                LiquidTheme(LiquidThemeSpec::system(scheme), || {
                    Column(Modifier::empty(), ColumnSpec::default(), || {
                        for spec in [GlassButtonSpec::glass(), GlassButtonSpec::prominent()] {
                            GlassButton(
                                Modifier::empty(),
                                spec.clone(),
                                || {},
                                move || GlassButtonLabel("Continue".into(), spec.clone()),
                            );
                        }
                        GlassSurface(
                            Modifier::empty().size(Size::new(60.0, 40.0)),
                            Glass::lens(),
                            || {},
                        );
                    });
                });
            },
        );
    });
    robot.wait_for_idle();
    let tints = boxes(&mut robot, |node| {
        let layer = node.node_data.modifier_slices().graphics_layer();
        layer
            .and_then(|layer| layer.backdrop_effect.clone())
            .and_then(|effect| effect.placeholder())
            .map(|placeholder| placeholder.color)
            .into_iter()
            .collect()
    });
    let [plain, prominent, lens] = tints[..] else {
        panic!("two buttons and a lens, found {}", tints.len());
    };
    Faces {
        plain,
        prominent,
        lens,
    }
}

#[test]
fn a_lens_stays_as_it_is_under_both_settings() {
    for scheme in [SchemeMode::Light, SchemeMode::Dark] {
        let rest = faces(scheme, AccessibilityOptions::default());
        let options = AccessibilityOptions {
            reduce_transparency: true,
            increase_contrast: true,
            ..Default::default()
        };
        assert_eq!(faces(scheme, options).lens, rest.lens);
    }
}

#[test]
fn less_transparency_fills_each_glass_with_its_own_color() {
    for (scheme, surface) in [
        (SchemeMode::Light, Color::WHITE),
        (SchemeMode::Dark, Color::from_rgb_u8(28, 28, 30)),
    ] {
        let options = AccessibilityOptions {
            reduce_transparency: true,
            ..Default::default()
        };
        let shown = faces(scheme, options);
        assert_eq!(shown.plain, surface);
        assert_eq!(
            shown.prominent,
            accent(scheme),
            "white letters need the accent"
        );
    }
}

#[test]
fn more_contrast_covers_plain_glass_and_changes_the_accent() {
    for (scheme, covered, accent) in [
        (SchemeMode::Light, 0.45, Color::from_rgb_u8(30, 110, 244)),
        (SchemeMode::Dark, 0.84, Color::from_rgb_u8(92, 184, 255)),
    ] {
        let options = AccessibilityOptions {
            increase_contrast: true,
            ..Default::default()
        };
        let rest = faces(scheme, AccessibilityOptions::default());
        let shown = faces(scheme, options);
        assert!(rest.plain.a() < covered);
        assert!(shown.plain.a() >= covered);
        assert_eq!(shown.prominent, accent);
    }
}

// Whether the lens of a switch changes while a finger holds it.
fn a_held_switch_changes(reduce_motion: bool) -> bool {
    set_platform_accessibility_options(AccessibilityOptions {
        reduce_motion,
        ..Default::default()
    });
    let mut robot = create_headless_robot_test(200, 100, || {
        LiquidTheme(LiquidThemeSpec::system(SchemeMode::Light), || {
            LiquidToggle(Modifier::empty(), false, |_| {});
        });
    });
    robot.wait_for_idle();
    let lens = |robot: &mut RobotTestRule<TestRenderer>| {
        boxes(robot, |node| {
            let layer = node.node_data.modifier_slices().graphics_layer();
            layer
                .and_then(|layer| layer.backdrop_effect.clone())
                .into_iter()
                .collect()
        })
    };
    let rest = lens(&mut robot);
    robot.mouse_move(20.0, 14.0);
    robot.mouse_down();
    robot.wait_for_idle();
    let held = lens(&mut robot);
    set_platform_accessibility_options(AccessibilityOptions::default());
    held != rest
}

#[test]
fn a_switch_grows_no_lens_with_less_motion() {
    assert!(a_held_switch_changes(false), "a finger lifts the lens");
    assert!(!a_held_switch_changes(true), "the switch stays as it is");
}
