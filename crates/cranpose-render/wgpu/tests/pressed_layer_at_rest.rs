use std::{cell::RefCell, rc::Rc};

use cranpose_app_shell::AppShell;
use cranpose_core::{MutableState, location_key, mutableStateOf, remember};
use cranpose_ui::{
    Alignment, Color, ContentScale, Image, LayerShape, Modifier, RoundedCornerShape, TextStyle,
    composable,
    widgets::{Box, BoxSpec, Column, ColumnSpec, Text},
};
use cranpose_ui_graphics::ImageBitmap;

use crate::support;

const WIDTH: u32 = 220;
const HEIGHT: u32 = 120;
const REST: f32 = 1.06;

// What a scaled button draws through: a surface for its rounded clip, a
// surface for its picture, or none while its scale stands still.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Look {
    Clipped,
    Picture,
    Plain,
}

#[derive(Clone, Copy, PartialEq)]
struct Pressed {
    scale: MutableState<f32>,
    selected: MutableState<bool>,
}

// A button that grows under a press and takes another color on the way.
#[composable]
fn GrowingButton(look: Look, pressed: Pressed) {
    Box(
        Modifier::empty().padding(20.0),
        BoxSpec::default(),
        move || {
            Column(
                Modifier::empty()
                    .size_points(160.0, 64.0)
                    .graphics_layer_block(move |layer| {
                        layer.scale_x = pressed.scale.get();
                        layer.scale_y = pressed.scale.get();
                        if look == Look::Clipped {
                            layer.clip = true;
                            layer.shape = LayerShape::Rounded(RoundedCornerShape::uniform(18.0));
                        }
                    })
                    .background(if pressed.selected.get() {
                        Color(0.1, 0.4, 0.9, 1.0)
                    } else {
                        Color(0.3, 0.3, 0.3, 1.0)
                    }),
                ColumnSpec::default(),
                move || {
                    Text(
                        "Search",
                        Modifier::empty().padding(12.0),
                        TextStyle::default(),
                    );
                    if look == Look::Picture {
                        Image(
                            ImageBitmap::from_rgba8(2, 2, [200, 90, 40, 255].repeat(4))
                                .expect("a solid image"),
                            None,
                            Modifier::empty().size_points(24.0, 12.0),
                            Alignment::CENTER,
                            ContentScale::FillBounds,
                            1.0,
                            None,
                        );
                    }
                },
            );
        },
    );
}

// The picture the button rests in after a press that the frames of `steps`
// saw, each at its scale, with the button selected from the step `selected`.
// `None` where no headless device starts.
fn at_rest(look: Look, steps: &[f32], selected: usize) -> Option<Vec<u8>> {
    let (_lock, renderer) = support::headless_renderer_parts().ok()?;
    let state = Rc::new(RefCell::new(None));
    let state_for_app = Rc::clone(&state);
    let mut shell = AppShell::new(
        renderer,
        location_key(file!(), line!(), column!()),
        move || {
            let pressed = remember(|| Pressed {
                scale: mutableStateOf(1.0),
                selected: mutableStateOf(false),
            })
            .with(|pressed| *pressed);
            *state_for_app.borrow_mut() = Some(pressed);
            GrowingButton(look, pressed);
        },
    );
    shell.set_viewport(WIDTH as f32, HEIGHT as f32);
    shell.set_buffer_size(WIDTH, HEIGHT);
    support::settle(|| support::update_and_capture(&mut shell, WIDTH, HEIGHT));
    let pressed = state.borrow().expect("the button composed");
    for (step, &scale) in steps.iter().chain([&REST]).enumerate() {
        shell.debug_enter_app_context(|| {
            pressed.scale.set(scale);
            pressed.selected.set(step >= selected);
        });
        support::update_and_capture(&mut shell, WIDTH, HEIGHT);
    }
    let rest = support::settle(|| support::update_and_capture(&mut shell, WIDTH, HEIGHT));
    Some(rest.pixels)
}

#[test]
fn a_pressed_layer_rests_in_one_picture_whatever_frames_its_motion_had() {
    for look in [Look::Clipped, Look::Picture, Look::Plain] {
        let presses = [
            (&[1.001, 1.02, 1.05, 1.08][..], 2),
            (&[1.006, 1.03, 1.045, 1.07][..], 1),
            (&[1.015, 1.075, 1.08][..], 1),
        ]
        .map(|(steps, selected)| at_rest(look, steps, selected));
        let [Some(first), Some(second), Some(third)] = presses else {
            eprintln!("skipping (headless WGPU init failed)");
            return;
        };
        support::assert_same_bytes(&format!("{look:?}, second press"), WIDTH, &first, &second);
        support::assert_same_bytes(&format!("{look:?}, third press"), WIDTH, &first, &third);
    }
}
