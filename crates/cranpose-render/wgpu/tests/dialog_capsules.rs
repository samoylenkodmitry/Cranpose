// The capsules of a dialog change the light of its face by the same amount
// over any screen, as those of iOS do.

use cranpose_app_shell::AppShell;
use cranpose_core::location_key;
use cranpose_liquid::prelude::*;
use cranpose_macros::composable;
use cranpose_render_common::Renderer;
use cranpose_ui::{
    Alignment, Modifier,
    widgets::{Box, BoxSpec},
};
use cranpose_ui_graphics::Color;

use crate::support;

const SCREEN: (u32, u32) = (402, 874);

#[derive(Clone, Copy, Debug, PartialEq)]
enum Dialog {
    Alert,
    Confirmation,
}

fn actions(scope: &LiquidAlertScope) {
    scope.action("Delete", LiquidAlertRole::Destructive, || {});
    scope.action("Cancel", LiquidAlertRole::Cancel, || {});
}

#[composable]
fn OpenDialog(dialog: Dialog, scheme: SchemeMode, gray: f32) {
    LiquidTheme(LiquidThemeSpec::system(scheme), move || {
        Box(
            Modifier::empty()
                .fill_max_size()
                .background(Color::rgba(gray, gray, gray, 1.0)),
            BoxSpec::default().content_alignment(Alignment::CENTER),
            move || match dialog {
                Dialog::Alert => LiquidAlertDialog(true, || {}, "Delete?", "It goes.", actions),
                Dialog::Confirmation => LiquidConfirmationDialog(
                    Modifier::empty().width(300.0).height(44.0),
                    true,
                    || {},
                    "Delete?",
                    "It goes.",
                    actions,
                    || {},
                ),
            },
        );
    });
}

// The red level of the face right above the lowest capsule on the left of the
// card, and the one of this capsule.
fn face_and_capsule(dialog: Dialog, scheme: SchemeMode, gray: f32) -> (u8, u8) {
    let (_lock, mut renderer) = support::headless_renderer_parts().expect("a renderer");
    renderer.attach_app_context_services(&cranpose_ui::AppContext::new());
    let key = location_key(file!(), line!(), column!());
    let mut shell = AppShell::new(renderer, key, move || OpenDialog(dialog, scheme, gray));
    let (width, height) = SCREEN;
    shell.set_viewport(width as f32, height as f32);
    shell.set_buffer_size(width, height);
    for _ in 0..120 {
        shell.update_after_exact_interval(std::time::Duration::from_millis(16));
    }
    let frame = support::settle(|| {
        let (frame, stats) = support::warm_shell_frame(&mut shell, width, height);
        (stats, frame)
    });
    // The left side and the bottom of a card. Its lowest capsule is 48 points
    // tall and 16 points in from both.
    let (left, bottom) = match dialog {
        Dialog::Alert => (41, 513),
        Dialog::Confirmation => (81, 402),
    };
    let red = |x: u32, y: u32| frame.pixels[((y * width + x) * 4) as usize];
    let x = left + 16 + 14;
    (red(x, bottom - 16 - 48 - 8), red(x, bottom - 16 - 24))
}

#[test]
fn a_capsule_adds_as_much_light_to_a_dark_face_over_every_screen() {
    for dialog in [Dialog::Alert, Dialog::Confirmation] {
        for gray in [0.0, 0.5, 1.0] {
            let (face, capsule) = face_and_capsule(dialog, SchemeMode::Dark, gray);
            assert!(
                (27..=29).contains(&capsule.saturating_sub(face)),
                "{dialog:?} over {gray}: the face reads {face}, its capsule {capsule}"
            );
        }
    }
}

#[test]
fn a_capsule_takes_a_seventh_of_the_light_of_a_light_face() {
    for dialog in [Dialog::Alert, Dialog::Confirmation] {
        for gray in [0.0, 0.5, 1.0] {
            let (face, capsule) = face_and_capsule(dialog, SchemeMode::Light, gray);
            let expected = f32::from(face) * (1.0 - 35.0 / 255.0);
            assert!(
                (f32::from(capsule) - expected).abs() <= 1.5,
                "{dialog:?} over {gray}: the face reads {face}, its capsule {capsule}"
            );
        }
    }
}
