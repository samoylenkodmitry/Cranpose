// The layout that focus, keys and the robot read follows a layer that moves
// without a layout pass. A dialog that springs up moves so.

use std::{cell::Cell, rc::Rc};

use cranpose_core::{MutableState, rememberMutableStateOf};
use cranpose_testing::create_headless_robot_test;
use cranpose_ui::{Box, BoxSpec, GraphicsLayer, Modifier, Text, TextStyle};

#[test]
fn a_text_is_found_where_its_layer_moved_it() {
    let away: Rc<Cell<Option<MutableState<f32>>>> = Rc::default();
    let clicked = Rc::new(Cell::new(false));
    let (slot, clicks) = (Rc::clone(&away), Rc::clone(&clicked));
    let mut robot = create_headless_robot_test(200, 300, move || {
        let away = rememberMutableStateOf(|| 100.0_f32);
        slot.set(Some(away));
        let clicks = Rc::clone(&clicks);
        Box(
            Modifier::empty().graphics_layer(move || GraphicsLayer {
                translation_y: away.get(),
                ..Default::default()
            }),
            BoxSpec::default(),
            move || {
                let clicks = Rc::clone(&clicks);
                Text(
                    "row",
                    Modifier::empty()
                        .size_points(200.0, 50.0)
                        .clickable(move |_| clicks.set(true)),
                    TextStyle::default(),
                );
            },
        );
    });
    let mut top = || robot.find_by_text("row").bounds().map(|bounds| bounds.y);
    assert_eq!(top(), Some(100.0));
    away.get().expect("composed row").set(0.0);
    assert_eq!(top(), Some(0.0));
    assert!(robot.find_by_text("row").click());
    assert!(clicked.get(), "the click missed the row");
}
