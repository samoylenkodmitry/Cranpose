use winit::event::{ButtonId, ElementState};

use super::RawButtons;

const LEFT: ButtonId = 0;
const RIGHT: ButtonId = 1;

fn after(window_press_seen: bool, changes: &[(ButtonId, ElementState)]) -> RawButtons {
    let mut buttons = RawButtons::default();
    if window_press_seen {
        buttons.change(LEFT, ElementState::Pressed);
    }
    buttons.note_window_press();
    for &(button, state) in changes {
        buttons.change(button, state);
    }
    buttons
}

#[test]
fn the_buttons_are_up_once_the_pressed_one_goes_up() {
    for seen in [true, false] {
        assert!(!after(seen, &[]).are_up());
        assert!(after(seen, &[(LEFT, ElementState::Released)]).are_up());
    }
}

#[test]
fn a_click_of_another_button_leaves_the_pressed_one_down() {
    let click = [
        (RIGHT, ElementState::Pressed),
        (RIGHT, ElementState::Released),
    ];
    for seen in [true, false] {
        assert!(!after(seen, &click).are_up());
    }
}
