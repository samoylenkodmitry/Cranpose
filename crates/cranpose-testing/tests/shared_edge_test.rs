//! A press on the edge that two controls share is a press of one of them, as
//! in Compose, where a node holds its left and top edges alone.

use std::{cell::RefCell, rc::Rc};

use cranpose_testing::create_headless_robot_test;
use cranpose_ui::{
    Box, BoxSpec, Column, ColumnSpec, Modifier, MutableInteractionSource, Row, RowSpec, Size,
    rememberMutableInteractionSource,
};

#[derive(Default)]
struct Cells {
    sources: Vec<(&'static str, MutableInteractionSource)>,
    clicks: Vec<&'static str>,
}

// The cells that show a press at (`x`, `y`) and those that its release clicks,
// among two rows of two cells, each 100 by 40.
fn press_at(x: f32, y: f32) -> (Vec<&'static str>, Vec<&'static str>) {
    let cells: Rc<RefCell<Cells>> = Rc::default();
    let shown = Rc::clone(&cells);
    let mut robot = create_headless_robot_test(400, 200, move || {
        let shown = Rc::clone(&shown);
        Column(Modifier::empty(), ColumnSpec::default(), move || {
            for names in [["top left", "top right"], ["bottom left", "bottom right"]] {
                let shown = Rc::clone(&shown);
                Row(Modifier::empty(), RowSpec::default(), move || {
                    for name in names {
                        let source = rememberMutableInteractionSource();
                        shown.borrow_mut().sources.push((name, source));
                        let clicked = Rc::clone(&shown);
                        Box(
                            Modifier::empty()
                                .size(Size::new(100.0, 40.0))
                                .press_interaction_source(source)
                                .clickable(move |_| clicked.borrow_mut().clicks.push(name)),
                            BoxSpec::default(),
                            || {},
                        );
                    }
                });
            }
        });
    });
    robot.wait_for_idle();
    let pressed: Vec<_> = (cells.borrow().sources.iter())
        .map(|&(name, source)| (name, source.collectIsPressedAsState()))
        .collect();
    robot.mouse_move(x, y);
    robot.mouse_down();
    robot.wait_for_idle();
    let held = pressed
        .iter()
        .filter(|(_, pressed)| pressed.value())
        .map(|&(name, _)| name)
        .collect();
    robot.mouse_up();
    robot.wait_for_idle();
    (held, std::mem::take(&mut cells.borrow_mut().clicks))
}

#[test]
fn a_press_on_a_shared_edge_holds_one_control() {
    for (x, y, cell) in [
        (100.0, 20.0, "top right"),
        (50.0, 40.0, "bottom left"),
        (100.0, 40.0, "bottom right"),
        (0.0, 0.0, "top left"),
    ] {
        assert_eq!(press_at(x, y), (vec![cell], vec![cell]), "at {x}, {y}");
    }
}
