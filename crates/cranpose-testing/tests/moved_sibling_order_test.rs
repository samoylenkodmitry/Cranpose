//! Children that cover one another change places while their parent keeps its
//! size: the last one is drawn on top, takes the tap and comes last for a
//! screen reader.

use std::{cell::Cell, rc::Rc};

use cranpose_core::{MutableState, key, rememberMutableStateOf};
use cranpose_macros::composable;
use cranpose_render_common::scene_store::{ItemRef, LayerRef};
use cranpose_testing::{
    RobotTestRule, TestRenderer, create_headless_robot_test, placed_semantics_from_shell,
};
use cranpose_ui::{Box, BoxSpec, Modifier, Size, Text, TextStyle};

type Names = Vec<&'static str>;
type Tapped = Rc<Cell<&'static str>>;

/// The composable that reads the order of the children.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Reader {
    /// One around the children's parent.
    Screen,
    /// One without a node of its own, inside the parent.
    Group,
}

#[composable]
fn Card(name: &'static str, tapped: Tapped) {
    Box(
        Modifier::empty()
            .size(Size::new(100.0, 100.0))
            .test_tag(name)
            .clickable(move |_| tapped.set(name)),
        BoxSpec::default(),
        move || {
            Text(name, Modifier::empty(), TextStyle::default());
        },
    );
}

#[composable]
fn Cards(names: Names, tapped: Tapped) {
    for name in names {
        let tapped = Rc::clone(&tapped);
        key(name, move || Card(name, tapped));
    }
}

#[composable]
fn Group(order: MutableState<Names>, tapped: Tapped) {
    Cards(order.get(), tapped);
}

#[composable]
fn Screen(reader: Reader, order: MutableState<Names>, tapped: Tapped) {
    let names = match reader {
        Reader::Screen => order.get(),
        Reader::Group => Vec::new(),
    };
    Box(
        Modifier::empty(),
        BoxSpec::default(),
        move || match reader {
            Reader::Screen => Cards(names.clone(), Rc::clone(&tapped)),
            Reader::Group => Group(order, Rc::clone(&tapped)),
        },
    );
}

fn drawn_texts(layer: LayerRef<'_>, texts: &mut Vec<String>) {
    for item in layer.items() {
        match item {
            ItemRef::Layer(child) | ItemRef::Leaf(child) => drawn_texts(child, texts),
            ItemRef::Text(text) => texts.push(text.render_text.text().to_owned()),
            _ => {}
        }
    }
}

// The children from the lowest to the topmost one, as the scene draws them,
// and in the order of a screen reader.
fn drawn_and_spoken(robot: &mut RobotTestRule<TestRenderer>) -> (Vec<String>, Vec<String>) {
    let mut drawn = Vec::new();
    let shell = robot.shell_mut();
    drawn_texts(shell.scene().root_layer().expect("a scene"), &mut drawn);
    let semantics = placed_semantics_from_shell(shell).expect("semantics");
    let controls = semantics.controls().into_iter();
    let spoken = controls.filter_map(|control| control.test_tag.clone());
    (drawn, spoken.collect())
}

#[test]
fn children_that_change_places_are_drawn_tapped_and_spoken_in_the_new_order() {
    let orders: [Names; 5] = [
        vec!["one", "two", "three"],
        vec!["three", "one", "two"],
        vec!["one", "three", "two"],
        vec!["two", "three", "one"],
        vec!["one", "two", "three"],
    ];
    let mut wrong = Vec::new();
    for reader in [Reader::Screen, Reader::Group] {
        let tapped = Tapped::default();
        let given: Rc<Cell<Option<MutableState<Names>>>> = Rc::default();
        let mut robot = create_headless_robot_test(200, 200, {
            let (first, given, tapped) = (orders[0].clone(), Rc::clone(&given), Rc::clone(&tapped));
            move || {
                let order = rememberMutableStateOf(|| first.clone());
                given.set(Some(order));
                Screen(reader, order, Rc::clone(&tapped));
            }
        });
        robot.shell_mut().set_semantics_enabled(true);
        robot.wait_for_idle();
        let order = given.get().expect("the screen is composed");
        for names in &orders {
            let revision = robot.shell_mut().semantics_snapshot_revision();
            let moves = order.get() != *names;
            order.set(names.clone());
            robot.wait_for_idle();
            let told = robot.shell_mut().semantics_snapshot_revision() != revision;
            let (drawn, spoken) = drawn_and_spoken(&mut robot);
            assert!(robot.click_at(80.0, 80.0));
            let expected: Vec<String> = names.iter().map(ToString::to_string).collect();
            let seen = (drawn, tapped.get(), spoken, told || !moves);
            if seen != (expected.clone(), names[2], expected, true) {
                wrong.push((reader, names, seen));
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "wrong as (drawn, tapped, spoken, a screen reader is told): {wrong:#?}"
    );
}
