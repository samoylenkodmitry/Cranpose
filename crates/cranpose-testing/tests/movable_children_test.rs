// Movable children go from parent to parent. Each parent goes when the next
// one takes them, so a new parent may stand where an earlier one stood. The
// children stand where their present parent places them.

use std::{cell::Cell, rc::Rc};

use cranpose_core::{MutableState, key, rememberMovableContentOf, rememberMutableStateOf};
use cranpose_testing::create_headless_robot_test;
use cranpose_ui::{Box, BoxSpec, Column, ColumnSpec, Modifier, Row, RowSpec, Size};

const TAGS: [&str; 3] = ["first", "second", "third"];
const MOVES: u32 = 60;

fn tiles(step: MutableState<u32>) {
    for tag in TAGS {
        let size = Modifier::empty().size(Size::new(10.0, 10.0)).test_tag(tag);
        // The middle one fills what the others leave, in every third parent.
        let modifier = if tag == TAGS[1] && step.get().is_multiple_of(3) {
            Modifier::empty().weight(1.0).then(size)
        } else {
            size
        };
        Box(modifier, BoxSpec::default(), || {});
    }
}

#[test]
fn movable_children_stand_where_each_new_parent_places_them() {
    let slot: Rc<Cell<Option<MutableState<u32>>>> = Rc::default();
    let installed = Rc::clone(&slot);
    let mut robot = create_headless_robot_test(200, 200, move || {
        let step = rememberMutableStateOf(|| 1u32);
        installed.set(Some(step));
        let content = rememberMovableContentOf(move || tiles(step));
        let size = Modifier::empty().size(Size::new(100.0, 100.0));
        key(step.get(), || {
            if step.get().is_multiple_of(2) {
                Row(size, RowSpec::default(), move || content.show());
            } else {
                Column(size, ColumnSpec::default(), move || content.show());
            }
        });
    });
    let step = slot.take().expect("composed");
    for at in 1..=MOVES {
        step.set(at);
        robot.wait_for_idle();
        let weighted = at.is_multiple_of(3);
        let along = [0.0, 10.0, if weighted { 90.0 } else { 20.0 }];
        for (tag, along) in TAGS.into_iter().zip(along) {
            let bounds = robot.find_by_tag(tag).bounds().expect("placed");
            let expected = if at.is_multiple_of(2) {
                (along, 0.0)
            } else {
                (0.0, along)
            };
            assert_eq!((bounds.x, bounds.y), expected, "{tag} in parent {at}");
        }
    }
}
