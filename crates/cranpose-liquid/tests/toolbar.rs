// `LiquidToolbar` through the headless robot: each item reads as a button and
// runs its own action; the capsules sit 28 points in from the window's sides
// and bottom, 12 points apart; adjacent icons share one capsule and a text
// item between them splits it; flexible spaces share the free room. A capsule
// of icons lifts as one under a finger, and the finger's icon runs.

use std::rc::Rc;

use cranpose_core::CompositionLocalProvider;
use cranpose_liquid::prelude::*;
use cranpose_render_common::scene_store::{ItemRef, LayerRef};
use cranpose_testing::robot_assertions::assert_approx_eq;
use cranpose_ui::{
    Alignment, EdgeInsets, Modifier, Point, SemanticsWidgetRole, local_safe_area_insets,
    widgets::{Box, BoxSpec},
};

use crate::reader::{Log, Robot, hold, liquid_screen, middle, node, slide, tap_node};

// A toolbar at the bottom of a 400 by 800 window, built by `items`, which
// records each tap in the log.
fn toolbar(items: fn(&LiquidToolbarScope, &Log)) -> (Robot, Log) {
    toolbar_within(EdgeInsets::default(), items)
}

// The same toolbar in a window with the system bars `insets`.
fn toolbar_within(insets: EdgeInsets, items: fn(&LiquidToolbarScope, &Log)) -> (Robot, Log) {
    liquid_screen(move |log| {
        let record = Rc::clone(log);
        CompositionLocalProvider([local_safe_area_insets().provides(insets)], move || {
            let record = Rc::clone(&record);
            Box(
                Modifier::empty().fill_max_size(),
                BoxSpec::default().content_alignment(Alignment::BOTTOM_START),
                move || {
                    let record = Rc::clone(&record);
                    LiquidToolbar(Modifier::empty(), move |scope| items(scope, &record));
                },
            );
        });
    })
}

fn record(log: &Log, name: &'static str) -> impl Fn() + 'static {
    let log = Rc::clone(log);
    move || log.borrow_mut().push(name)
}

fn edit_share_delete(scope: &LiquidToolbarScope, log: &Log) {
    scope.button("Edit", record(log, "edit"));
    scope.flexible_space();
    scope.button("Share", record(log, "share"));
    scope.prominent_button("Delete", record(log, "delete"));
}

fn icons_text_icon(scope: &LiquidToolbarScope, log: &Log) {
    scope.icon_button(icons::SHARE, "Share", record(log, "share"));
    scope.icon_button(icons::TRASH, "Delete", record(log, "delete"));
    scope.button("Edit", record(log, "edit"));
    scope.icon_button(icons::PLUS, "Add", record(log, "add"));
    scope.flexible_space();
    scope.icon_button(icons::FOLDER, "Move", record(log, "move"));
}

const EXACT: f32 = 0.01;

// How much the most enlarged layer of the screen grows what it holds.
fn largest_lift(robot: &mut Robot) -> f32 {
    fn within(layer: LayerRef<'_>) -> f32 {
        let place = |x| layer.transform_to_parent().map_point(Point::new(x, 0.0)).x;
        let inner = layer
            .items()
            .map(|item| match item {
                ItemRef::Layer(inner) | ItemRef::Leaf(inner) => within(inner),
                _ => 1.0,
            })
            .fold(1.0_f32, f32::max);
        inner.max(place(1.0) - place(0.0))
    }
    within(robot.shell_mut().scene().root_layer().expect("a scene"))
}

#[test]
fn each_item_reads_as_a_button_and_runs_its_own_action() {
    let (mut robot, log) = toolbar(icons_text_icon);
    for label in ["Share", "Delete", "Edit", "Add", "Move"] {
        let role = node(&mut robot, label).widget_role;
        assert_eq!(role, Some(SemanticsWidgetRole::Button), "{label}");
        tap_node(&mut robot, label);
    }
    assert_eq!(*log.borrow(), ["share", "delete", "edit", "add", "move"]);
}

#[test]
fn capsules_sit_28_points_in_and_12_apart() {
    let (mut robot, _) = toolbar(edit_share_delete);
    let edit = node(&mut robot, "Edit").layout_bounds;
    let share = node(&mut robot, "Share").layout_bounds;
    let delete = node(&mut robot, "Delete").layout_bounds;
    for bounds in [edit, share, delete] {
        assert_approx_eq(bounds.height, 48.0, EXACT, "48 tall");
        assert_approx_eq(
            bounds.y + bounds.height,
            772.0,
            EXACT,
            "28 above the bottom",
        );
    }
    assert_approx_eq(edit.x, 28.0, EXACT, "28 from the leading side");
    assert_approx_eq(
        delete.x + delete.width,
        372.0,
        EXACT,
        "28 from the trailing side",
    );
    assert_approx_eq(delete.x - share.x - share.width, 12.0, EXACT, "12 apart");
}

#[test]
fn adjacent_icons_share_a_capsule_that_a_text_item_splits() {
    let (mut robot, _) = toolbar(icons_text_icon);
    let share = node(&mut robot, "Share").layout_bounds;
    let delete = node(&mut robot, "Delete").layout_bounds;
    let edit = node(&mut robot, "Edit").layout_bounds;
    let add = node(&mut robot, "Add").layout_bounds;
    let moved = node(&mut robot, "Move").layout_bounds;
    assert_approx_eq(share.x, 28.0, EXACT, "the pair starts 28 in");
    assert_approx_eq(delete.x, share.x + share.width, EXACT, "the pair abuts");
    assert_approx_eq(
        delete.x + delete.width - share.x,
        105.0,
        EXACT,
        "the pair's capsule",
    );
    assert_approx_eq(
        edit.x - delete.x - delete.width,
        12.0,
        EXACT,
        "the text item stands apart",
    );
    assert_approx_eq(
        add.x - edit.x - edit.width,
        12.0,
        EXACT,
        "the icon after it starts a capsule",
    );
    for lone in [add, moved] {
        assert_approx_eq(lone.width, 48.0, EXACT, "a lone icon is a 48 point circle");
    }
    assert_approx_eq(
        moved.x + moved.width,
        372.0,
        EXACT,
        "the last icon ends 28 in",
    );
}

#[test]
fn flexible_spaces_share_the_free_room() {
    fn centered(scope: &LiquidToolbarScope, log: &Log) {
        scope.flexible_space();
        scope.button("Edit", record(log, "edit"));
        scope.flexible_space();
    }
    let (mut robot, _) = toolbar(centered);
    let edit = node(&mut robot, "Edit").layout_bounds;
    let before = edit.x - 28.0 - 12.0;
    let after = 372.0 - edit.x - edit.width - 12.0;
    assert!(before > 100.0, "the spaces take the free room: {edit:?}");
    // Each space takes whole pixels, so the shares may differ by one.
    assert_approx_eq(before, after, 1.0, "equal shares");
}

#[test]
fn a_capsule_of_icons_lifts_as_one_and_runs_the_icon_under_the_finger() {
    for (label, name) in [("Share", "share"), ("Delete", "delete")] {
        let (mut robot, log) = toolbar(icons_text_icon);
        let at = middle(&mut robot, label);
        hold(&mut robot, at.x, at.y, 1_000);
        // The pair is 105 points wide and grows by 16, as native's.
        let lift = largest_lift(&mut robot);
        assert_approx_eq(lift, 121.0 / 105.0, 0.002, "the capsule under the finger");
        robot.mouse_up();
        robot.wait_for_motion();
        assert_approx_eq(largest_lift(&mut robot), 1.0, EXACT, "it falls back");
        assert_eq!(*log.borrow(), [name]);
    }
}

#[test]
fn a_finger_that_slides_along_a_capsule_runs_the_icon_it_went_down_on() {
    let (mut robot, log) = toolbar(icons_text_icon);
    let (share, delete) = (middle(&mut robot, "Share"), middle(&mut robot, "Delete"));
    hold(&mut robot, share.x, share.y, 100);
    slide(&mut robot, share, delete);
    robot.mouse_up();
    robot.wait_for_motion();
    assert_eq!(*log.borrow(), ["share"]);
}

#[test]
fn capsules_reach_over_a_home_indicator_and_stay_clear_of_wider_bars() {
    for (left, right, bottom, edges) in [
        (0.0, 0.0, 34.0, (28.0, 28.0, 28.0)),
        (0.0, 0.0, 48.0, (28.0, 28.0, 60.0)),
        (62.0, 0.0, 21.0, (74.0, 28.0, 28.0)),
    ] {
        let insets = EdgeInsets::from_components(left, 0.0, right, bottom);
        let (mut robot, _) = toolbar_within(insets, edit_share_delete);
        let edit = node(&mut robot, "Edit").layout_bounds;
        let delete = node(&mut robot, "Delete").layout_bounds;
        assert_approx_eq(edit.x, edges.0, EXACT, "from the leading side");
        assert_approx_eq(
            400.0 - delete.x - delete.width,
            edges.1,
            EXACT,
            "from the trailing side",
        );
        assert_approx_eq(
            800.0 - edit.y - edit.height,
            edges.2,
            EXACT,
            "above the bottom",
        );
    }
}
