// A text that stays on screen takes the size of a new density or font scale,
// as a text composed at that scale has it.

use cranpose_app_shell::AppShell;
use cranpose_ui::{Modifier, Text, TextStyle};

mod support;
use support::{CheckingRenderer, checking_shell, signature_of};

// About 1.500008: the two halves of its bits and those of 1.0 fold to one
// value, so a hash of 16 bits can take one scale for the other.
const SHARES_THE_FOLD_OF_ONE: f32 = f32::from_bits(0x3fc0_0040);

#[derive(Clone, Copy)]
struct Scale {
    density: f32,
    font: f32,
}

fn label_at(scale: Scale) -> AppShell<CheckingRenderer> {
    let (mut shell, _) = checking_shell(false, || {
        Text("Label", Modifier::empty(), TextStyle::default());
    });
    take(&mut shell, scale);
    shell.update();
    shell
}

fn take(shell: &mut AppShell<CheckingRenderer>, scale: Scale) {
    shell.set_density(scale.density);
    shell.set_font_scale(scale.font);
}

fn drawn(shell: &AppShell<CheckingRenderer>) -> Vec<String> {
    signature_of(shell.scene().root_layer()).expect("the label draws")
}

fn assert_follows(shell: &mut AppShell<CheckingRenderer>, scale: Scale) {
    let before = drawn(shell);
    shell.update();
    let after = drawn(shell);
    assert_eq!(
        after,
        drawn(&label_at(scale)),
        "the label draws as one composed at the scale"
    );
    assert_ne!(after, before, "the two scales draw the label alike");
}

#[test]
fn a_label_follows_a_font_scale_whose_bits_fold_as_those_of_the_last_one() {
    let (first, second) = (
        Scale {
            density: 1.0,
            font: 1.0,
        },
        Scale {
            density: 1.0,
            font: SHARES_THE_FOLD_OF_ONE,
        },
    );
    let mut shell = label_at(first);
    take(&mut shell, second);
    assert_follows(&mut shell, second);
}

#[test]
fn a_label_follows_a_window_to_a_monitor_of_another_density_and_font_scale() {
    let (first, second) = (
        Scale {
            density: 1.75,
            font: 2.0,
        },
        Scale {
            density: 2.5,
            font: 1.5,
        },
    );
    let mut shell = label_at(first);
    take(&mut shell, second);
    assert_follows(&mut shell, second);
}

#[test]
fn a_label_follows_the_last_of_65536_font_scales_between_two_frames() {
    let scale = |font| Scale { density: 1.0, font };
    let mut shell = label_at(scale(1.0));
    for _ in 0..32_768 {
        take(&mut shell, scale(1.5));
        take(&mut shell, scale(1.25));
    }
    assert_follows(&mut shell, scale(1.25));
}
