// A lazy list of `usize::MAX` items composes the rows that it shows and few
// more, at its start and after a jump to its middle.

use cranpose::{LazyItems, Robot, SemanticElement};
use cranpose_foundation::lazy::{rememberLazyListState, LazyListScope};
use cranpose_ui::{widgets::*, Color, LinearArrangement, Modifier, TextStyle};

use crate::{
    robot_exit, robot_launch,
    robot_page::{pass, press, see, see_no_more},
};

const MIDDLE: usize = usize::MAX / 2;
const LIST_HEIGHT: f32 = 400.0;
const ROW_HEIGHT: f32 = 40.0;
const ROW_GAP: f32 = 2.0;
// The rows that the list shows, and as many again kept beside them at most.
const SHOWN: usize = (LIST_HEIGHT / (ROW_HEIGHT + ROW_GAP)) as usize;

fn huge_list() {
    let list_state = rememberLazyListState();
    Column(
        Modifier::empty()
            .fill_max_size()
            .background(Color(0.08, 0.08, 0.12, 1.0)),
        ColumnSpec::new().vertical_arrangement(LinearArrangement::SpacedBy(10.0)),
        move || {
            LazyColumn(
                Modifier::empty().fill_max_width().height(LIST_HEIGHT),
                list_state,
                LazyColumnSpec::new().vertical_arrangement(LinearArrangement::SpacedBy(ROW_GAP)),
                |scope| {
                    scope.items(
                        LazyItems::new(usize::MAX).key(|index: usize| index as u64),
                        |index| {
                            Text(
                                format!("Item #{index}"),
                                Modifier::empty().fill_max_width().height(ROW_HEIGHT),
                                TextStyle::default(),
                            );
                        },
                    );
                },
            );
            Button(
                Modifier::empty().padding(8.0),
                ButtonSpec::default(),
                move || list_state.scroll_to_item(MIDDLE, 0.0),
                || {
                    Text("Jump to Middle", Modifier::empty(), TextStyle::default());
                },
            );
        },
    );
}

fn rows(element: &SemanticElement) -> usize {
    let own = element
        .text
        .as_deref()
        .is_some_and(|text| text.starts_with("Item #"));
    usize::from(own) + element.children.iter().map(rows).sum::<usize>()
}

fn composes_what_it_shows(robot: &Robot) {
    let composed: usize = match robot.get_semantics() {
        Ok(roots) => roots.iter().map(rows).sum(),
        Err(err) => robot_exit::fail(robot, &format!("read the page: {err}")),
    };
    if !(SHOWN..=2 * SHOWN).contains(&composed) {
        robot_exit::fail(
            robot,
            &format!("the list shows {SHOWN} rows and composed {composed}"),
        );
    }
    println!("  ✓ {composed} rows composed");
}

pub(crate) fn main() {
    env_logger::init();
    println!("=== Robot Lazy Huge List ===");

    robot_launch::launch("Robot Lazy Huge List", 800, 600)
        .with_test_driver(|robot| {
            robot_exit::arm_timeout(50);
            see(&robot, "Item #0");
            composes_what_it_shows(&robot);
            press(&robot, "Jump to Middle");
            see(&robot, &format!("Item #{MIDDLE}"));
            see_no_more(&robot, "Item #0");
            composes_what_it_shows(&robot);
            pass(&robot, "a list of usize::MAX items composes what it shows");
        })
        .run(huge_list);
}
