// `LiquidContextMenu` through the headless robot: a long press lifts the
// content at 1.15 times its size and opens the menu 16 points below it, or
// above it near the bottom edge; a menu that cannot centre on the lifted
// content lines up with its edge; both keep inside the safe area; the
// release that ends the long press keeps the menu open; a tap on an action
// runs it and closes the menu; a tap elsewhere closes it and runs nothing;
// the press that opened the menu slides onto an action, and lifting there
// runs it, while a lift elsewhere or on a disabled action, a lift without a
// slide and a cancelled press leave the menu open;
// the content shows exactly once in every frame of the lift and the return,
// and comes back with its state; a custom preview lifts at its own size;
// readers open the menu through the long press action. With a mouse and a
// keyboard, a secondary click opens the menu at the pointer and the menu key
// or Shift+F10 opens it below the focused content, both with the content in
// place. The open menu is a modal dialog for readers that takes focus and
// gives it back when it closes.

use std::rc::Rc;

use cranpose_core::{CompositionLocalProvider, NodeId, mutableStateOf, remember};
use cranpose_liquid::prelude::*;
use cranpose_testing::robot_assertions::{assert_approx_eq, find_semantics_node};
use cranpose_ui::{
    Alignment, EdgeInsets, Key, KeyEvent, LayoutBox, Modifier, Modifiers, Point, PointerButton,
    PointerSource, Rect, SemanticsNode, Size, local_safe_area_insets,
    widgets::{Box, BoxSpec, Text},
};

use crate::reader::{
    FRAME_NANOS, Log, Robot, hold, layers_over, liquid_screen, long_press_action, middle, node,
    nodes, slide, tap, tap_node,
};

const TILE: Size = Size {
    width: 160.0,
    height: 100.0,
};
const PREVIEW: Size = Size {
    width: 240.0,
    height: 160.0,
};

// Where the tile stands and what it lifts.
#[derive(Clone, Copy)]
struct Layout {
    alignment: Alignment,
    offset: Point,
    insets: EdgeInsets,
    // Whether the long press lifts a 240 by 160 preview in place of the tile.
    preview: bool,
    size: Size,
    share_enabled: bool,
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            alignment: Alignment::CENTER,
            offset: Point::ZERO,
            insets: EdgeInsets::default(),
            preview: false,
            size: TILE,
            share_enabled: true,
        }
    }
}

// A 160 by 100 tile whose context menu holds Copy, Share and Delete, in a
// 400 by 800 window. The tile counts its taps.
fn tile(layout: Layout) -> (Robot, Log) {
    liquid_screen(move |log| {
        let record = Rc::clone(log);
        CompositionLocalProvider([local_safe_area_insets().provides(layout.insets)], || {
            Box(
                Modifier::empty().fill_max_size(),
                BoxSpec::default().content_alignment(layout.alignment),
                move || {
                    let record = Rc::clone(&record);
                    let actions = move |scope: &LiquidMenuScope| {
                        for (label, entry, enabled) in [
                            ("Copy", "copy", true),
                            ("Share", "share", layout.share_enabled),
                        ] {
                            let record = Rc::clone(&record);
                            scope.item(LiquidMenuItem::new(label).enabled(enabled), move || {
                                record.borrow_mut().push(entry);
                            });
                        }
                        let record = Rc::clone(&record);
                        scope.item(LiquidMenuItem::new("Delete").destructive(), move || {
                            record.borrow_mut().push("delete");
                        });
                    };
                    let modifier = Modifier::empty()
                        .offset(layout.offset.x, layout.offset.y)
                        .size(layout.size);
                    if layout.preview {
                        LiquidContextMenuWithPreview(
                            modifier,
                            "Photo options",
                            actions,
                            || {
                                Box(Modifier::empty().size(PREVIEW), BoxSpec::default(), || {});
                            },
                            counter,
                        );
                    } else {
                        LiquidContextMenu(
                            modifier,
                            LiquidShape::RoundedRect(16.0),
                            "Photo options",
                            actions,
                            counter,
                        );
                    }
                },
            );
        });
    })
}

// The tile's content: a count of its taps, kept in a remembered state.
fn counter() {
    let taps = remember(|| mutableStateOf(0_u32)).with(|taps| *taps);
    Box(
        Modifier::empty()
            .fill_max_size()
            .clickable(move |_| taps.set(taps.get() + 1)),
        BoxSpec::default().content_alignment(Alignment::CENTER),
        move || {
            Text(
                format!("Taps {}", taps.get()),
                Modifier::empty(),
                liquid_typography().body,
            );
        },
    );
}

// Holds the pointer on (`x`, `y`) past the long press time, then lifts it.
fn long_press(robot: &mut Robot, x: f32, y: f32) {
    hold(robot, x, y, 800);
    robot.mouse_up();
    robot.wait_for_motion();
}

fn shown(robot: &mut Robot, label: &str) -> usize {
    nodes(robot)
        .iter()
        .filter(|node| node.label.as_deref() == Some(label))
        .count()
}

// Where each laid-out node that shows `text` stands, the overlay's
// included, before offsets and graphics-layer transforms. Readers see only
// the open menu, so this reads the layout tree.
fn placed_text(robot: &mut Robot, text: &str) -> Vec<Rect> {
    fn collect(node: &LayoutBox, text: &str, found: &mut Vec<Rect>) {
        if node
            .node_data
            .modifier_slices()
            .text_content()
            .is_some_and(|shown| shown == text)
        {
            found.push(node.rect);
        }
        for child in &node.children {
            collect(child, text, found);
        }
    }
    robot.shell_mut().with_layout_tree(|tree| {
        let mut found = Vec::new();
        if let Some(tree) = tree {
            collect(tree.root(), text, &mut found);
        }
        found
    })
}

// Frames on until the menu has closed and the content stands at `place`
// again, within half a second. Every frame shows the content once.
fn settle_back(robot: &mut Robot, text: &str, place: Rect) {
    for _ in 0..30 {
        robot.advance_time(FRAME_NANOS);
        let placed = placed_text(robot, text);
        assert_eq!(placed.len(), 1, "a frame of the return shows {text} once");
        if placed[0] == place && shown(robot, "Copy") == 0 {
            return;
        }
    }
    panic!("the content came back within half a second");
}

#[test]
fn a_long_press_opens_the_menu_16_points_below_the_lifted_content() {
    let (mut robot, log) = tile(Layout::default());
    assert_eq!(shown(&mut robot, "Copy"), 0, "the menu starts closed");
    long_press(&mut robot, 200.0, 400.0);
    // The lifted tile spans 400 ± 57.5; the menu's rows start 10 points
    // below its top edge.
    let copy = node(&mut robot, "Copy").target_bounds();
    assert_approx_eq(
        copy.y,
        400.0 + TILE.height * 1.15 * 0.5 + 16.0 + 10.0,
        1.0,
        "Copy's row starts 26 points below the lifted tile",
    );
    assert_approx_eq(copy.x, 75.0, 0.5, "the menu centres under the tile");
    let delete = node(&mut robot, "Delete").target_bounds();
    assert!(
        delete.y > copy.y,
        "the rows keep their order below the tile"
    );
    assert!(log.borrow().is_empty(), "the release ran no action");
}

#[test]
fn near_the_bottom_edge_the_menu_opens_above_the_lifted_content() {
    let (mut robot, _) = tile(Layout {
        alignment: Alignment::BOTTOM_CENTER,
        ..Layout::default()
    });
    long_press(&mut robot, 200.0, 750.0);
    let delete = node(&mut robot, "Delete").target_bounds();
    let copy = node(&mut robot, "Copy").target_bounds();
    // The lifted tile keeps 16 points above the window's bottom edge.
    let lifted_top = 800.0 - 16.0 - TILE.height * 1.15;
    assert_approx_eq(
        delete.y + delete.height,
        lifted_top - 16.0 - 10.0,
        1.0,
        "Delete's row ends 26 points above the lifted tile",
    );
    assert!(
        copy.y < delete.y,
        "the rows keep their order above the tile"
    );
}

#[test]
fn the_lifted_content_and_the_menu_keep_inside_the_safe_area() {
    let (mut robot, _) = tile(Layout {
        alignment: Alignment::BOTTOM_CENTER,
        insets: EdgeInsets {
            bottom: 34.0,
            ..EdgeInsets::default()
        },
        ..Layout::default()
    });
    long_press(&mut robot, 200.0, 750.0);
    let delete = node(&mut robot, "Delete").target_bounds();
    let lifted_top = 800.0 - 34.0 - 16.0 - TILE.height * 1.15;
    assert_approx_eq(
        delete.y + delete.height,
        lifted_top - 16.0 - 10.0,
        1.0,
        "the lifted tile keeps 16 points above the home indicator's inset",
    );
}

#[test]
fn a_menu_that_cannot_centre_lines_up_with_the_lifted_edge() {
    // The tile's centre sits at x 129: the lifted tile spans 37 to 221, and a
    // menu centred under it would start at 4, inside the 16 point margin.
    let (mut robot, _) = tile(Layout {
        offset: Point::new(-71.0, 0.0),
        ..Layout::default()
    });
    long_press(&mut robot, 129.0, 400.0);
    let copy = node(&mut robot, "Copy").target_bounds();
    assert_approx_eq(
        copy.x,
        129.0 - TILE.width * 1.15 * 0.5,
        0.5,
        "the menu lines up with the lifted tile's left edge",
    );
}

#[test]
fn a_custom_preview_lifts_at_its_own_size_with_the_menu_below_it() {
    let (mut robot, _) = tile(Layout {
        preview: true,
        ..Layout::default()
    });
    long_press(&mut robot, 200.0, 400.0);
    let copy = node(&mut robot, "Copy").target_bounds();
    assert_approx_eq(
        copy.y,
        400.0 + PREVIEW.height * 0.5 + 16.0 + 10.0,
        1.0,
        "Copy's row starts 26 points below the 160 point preview",
    );
}

#[test]
fn a_tap_on_an_action_runs_it_and_closes_the_menu() {
    let (mut robot, log) = tile(Layout::default());
    long_press(&mut robot, 200.0, 400.0);
    tap_node(&mut robot, "Share");
    robot.wait_for_motion();
    assert_eq!(*log.borrow(), ["share"]);
    assert_eq!(shown(&mut robot, "Copy"), 0, "the menu closed");
}

#[test]
fn a_tap_outside_closes_the_menu_and_runs_nothing() {
    let (mut robot, log) = tile(Layout::default());
    long_press(&mut robot, 200.0, 400.0);
    tap(&mut robot, 20.0, 80.0);
    robot.wait_for_motion();
    assert_eq!(shown(&mut robot, "Copy"), 0, "the menu closed");
    assert!(log.borrow().is_empty(), "no action ran");
}

// Presses the middle of the tile with a finger until its menu stands open.
fn hold_open(robot: &mut Robot) {
    robot
        .shell_mut()
        .primary()
        .set_pointer_source(PointerSource::Touch);
    hold(robot, 200.0, 400.0, 800);
    robot.wait_for_motion();
    assert!(shown(robot, "Copy") > 0, "the menu opens under the press");
}

const PRESS: Point = Point { x: 200.0, y: 400.0 };
const OUTSIDE: Point = Point { x: 20.0, y: 80.0 };

#[test]
fn a_press_opens_the_menu_after_750_milliseconds() {
    let (mut robot, _) = tile(Layout::default());
    hold(&mut robot, 200.0, 400.0, 750);
    assert_eq!(
        shown(&mut robot, "Copy"),
        0,
        "a shorter press opens nothing"
    );
    robot.advance_time(50_000_000);
    robot.wait_for_motion();
    assert!(shown(&mut robot, "Copy") > 0, "750 ms open the menu");
}

#[test]
fn the_press_that_opened_the_menu_slides_onto_an_action_and_runs_it() {
    let (mut robot, log) = tile(Layout::default());
    hold_open(&mut robot);
    let delete = middle(&mut robot, "Delete");
    slide(&mut robot, PRESS, delete);
    let share = middle(&mut robot, "Share");
    slide(&mut robot, delete, share);
    assert!(log.borrow().is_empty(), "a slide runs nothing");
    robot.mouse_up();
    robot.wait_for_motion();
    assert_eq!(
        *log.borrow(),
        ["share"],
        "the lift runs the action below it"
    );
    assert_eq!(shown(&mut robot, "Copy"), 0, "the menu closed");

    // A menu that opens later with no press starts afresh.
    secondary_click(&mut robot, 125.0, 380.0);
    assert!(shown(&mut robot, "Copy") > 0, "the menu stays open");
    assert_eq!(*log.borrow(), ["share"], "the old lift runs nothing again");
}

#[test]
fn a_lift_outside_the_menu_leaves_it_open_and_runs_nothing() {
    let (mut robot, log) = tile(Layout::default());
    hold_open(&mut robot);
    let share = middle(&mut robot, "Share");
    slide(&mut robot, PRESS, share);
    slide(&mut robot, share, OUTSIDE);
    robot.mouse_up();
    robot.wait_for_motion();
    assert!(log.borrow().is_empty(), "no action ran");
    tap_node(&mut robot, "Copy");
    robot.wait_for_motion();
    assert_eq!(*log.borrow(), ["copy"], "the open menu takes taps");
}

#[test]
fn a_lift_without_a_slide_runs_no_action_under_the_finger() {
    // The menu fits on neither side of a 700 point tall tile, so it stands
    // over the press.
    let (mut robot, log) = tile(Layout {
        size: Size::new(160.0, 700.0),
        ..Layout::default()
    });
    hold_open(&mut robot);
    let share = middle(&mut robot, "Share");
    long_press(&mut robot, 20.0, 80.0);
    assert_eq!(
        shown(&mut robot, "Copy"),
        0,
        "a tap outside closes the menu"
    );
    hold(&mut robot, share.x, share.y, 800);
    robot.wait_for_motion();
    let row = node(&mut robot, "Share").target_bounds();
    assert!(row.contains(share.x, share.y), "Share is under the press");
    robot.mouse_up();
    robot.wait_for_motion();
    assert!(log.borrow().is_empty(), "no action ran");
    assert!(shown(&mut robot, "Copy") > 0, "the menu stays open");
}

#[test]
fn a_disabled_action_runs_on_neither_a_slide_nor_a_tap() {
    let (mut robot, log) = tile(Layout {
        share_enabled: false,
        ..Layout::default()
    });
    hold_open(&mut robot);
    let share = middle(&mut robot, "Share");
    slide(&mut robot, PRESS, share);
    robot.mouse_up();
    robot.wait_for_motion();
    tap(&mut robot, share.x, share.y);
    robot.wait_for_motion();
    assert!(log.borrow().is_empty(), "no action ran");
    assert!(shown(&mut robot, "Copy") > 0, "the menu stays open");
    let tree = robot.shell_mut().semantics_tree().expect("semantics");
    let row = find_semantics_node(tree.root(), &|node| {
        node.description.as_deref() == Some("Share")
    })
    .expect("readers see the disabled action");
    assert!(!row.enabled, "readers hear that it is disabled");
}

#[test]
fn a_cancelled_press_leaves_the_menu_open_and_runs_nothing() {
    let (mut robot, log) = tile(Layout::default());
    hold_open(&mut robot);
    let share = middle(&mut robot, "Share");
    slide(&mut robot, PRESS, share);
    robot.shell_mut().cancel_gesture();
    robot.mouse_up();
    robot.wait_for_motion();
    assert!(log.borrow().is_empty(), "no action ran");
    tap_node(&mut robot, "Delete");
    robot.wait_for_motion();
    assert_eq!(*log.borrow(), ["delete"], "the open menu takes taps");
}

#[test]
fn a_press_on_the_open_menu_slides_too() {
    let (mut robot, log) = tile(Layout::default());
    long_press(&mut robot, 200.0, 400.0);
    let (copy, delete) = (middle(&mut robot, "Copy"), middle(&mut robot, "Delete"));
    robot.mouse_move(copy.x, copy.y);
    robot.mouse_down();
    slide(&mut robot, copy, OUTSIDE);
    robot.mouse_up();
    robot.wait_for_motion();
    assert!(log.borrow().is_empty(), "a lift outside runs nothing");
    robot.mouse_move(copy.x, copy.y);
    robot.mouse_down();
    slide(&mut robot, copy, delete);
    robot.mouse_up();
    robot.wait_for_motion();
    assert_eq!(
        *log.borrow(),
        ["delete"],
        "the lift runs the action below it"
    );
}

#[test]
fn a_drag_of_the_secondary_button_runs_the_action_where_it_ends() {
    let (mut robot, log) = tile(Layout::default());
    let start = Point::new(125.0, 380.0);
    robot.mouse_move(start.x, start.y);
    robot
        .shell_mut()
        .primary()
        .mouse_button_pressed(PointerButton::Secondary);
    robot.wait_for_motion();
    let share = middle(&mut robot, "Share");
    slide(&mut robot, start, share);
    robot
        .shell_mut()
        .primary()
        .mouse_button_released(PointerButton::Secondary);
    robot.wait_for_motion();
    assert_eq!(*log.borrow(), ["share"]);
    assert_eq!(shown(&mut robot, "Copy"), 0, "the menu closed");
}

#[test]
fn the_content_shows_once_in_every_frame_of_the_lift_and_the_return() {
    let (mut robot, _) = tile(Layout::default());
    let place = placed_text(&mut robot, "Taps 0")[0];
    robot.mouse_move(200.0, 400.0);
    robot.mouse_down();
    for frame in 0..60 {
        robot.advance_time(FRAME_NANOS);
        assert_eq!(
            placed_text(&mut robot, "Taps 0").len(),
            1,
            "frame {frame} of the lift shows the content once"
        );
    }
    robot.mouse_up();
    assert!(shown(&mut robot, "Copy") > 0, "the menu opened");
    tap(&mut robot, 20.0, 80.0);
    settle_back(&mut robot, "Taps 0", place);
}

#[test]
fn the_content_comes_back_with_its_state_and_opens_again() {
    let (mut robot, _) = tile(Layout::default());
    tap(&mut robot, 200.0, 400.0);
    let place = placed_text(&mut robot, "Taps 1")[0];
    long_press(&mut robot, 200.0, 400.0);
    tap(&mut robot, 20.0, 80.0);
    settle_back(&mut robot, "Taps 1", place);
    tap(&mut robot, 200.0, 400.0);
    assert_eq!(
        placed_text(&mut robot, "Taps 2").len(),
        1,
        "the tile takes taps again"
    );
    long_press(&mut robot, 200.0, 400.0);
    assert!(shown(&mut robot, "Copy") > 0, "the menu opens again");
}

#[test]
fn readers_open_the_menu_through_the_long_press_action() {
    let (mut robot, _) = tile(Layout::default());
    let open = long_press_action(&mut robot, "Photo options");
    assert!(open.invoke(), "the tile took the long press");
    robot.wait_for_motion();
    assert!(shown(&mut robot, "Copy") > 0, "the menu opened");
}

// Presses and releases the secondary mouse button at (`x`, `y`), then runs
// the frames it starts.
fn secondary_click(robot: &mut Robot, x: f32, y: f32) {
    robot.mouse_move(x, y);
    let mut surface = robot.shell_mut().primary();
    surface.mouse_button_pressed(PointerButton::Secondary);
    surface.mouse_button_released(PointerButton::Secondary);
    robot.wait_for_motion();
}

// Presses and releases `key` with `modifiers` held, then runs the frames it
// starts.
fn press_key(robot: &mut Robot, key: Key, text: &str, modifiers: Modifiers) {
    robot
        .shell_mut()
        .on_key_event(&KeyEvent::key_down_with_modifiers(key, text, modifiers));
    robot.shell_mut().on_key_event(&KeyEvent::key_up(key));
    robot.wait_for_motion();
}

fn focused(robot: &mut Robot) -> Option<NodeId> {
    robot
        .shell_mut()
        .app_context()
        .enter(cranpose_ui::active_focus_target)
}

// The ids of `node` and every node under it.
fn subtree_ids(node: &SemanticsNode, ids: &mut Vec<NodeId>) {
    ids.push(node.node_id);
    for child in &node.children {
        subtree_ids(child, ids);
    }
}

#[test]
fn a_secondary_click_opens_the_menu_at_the_pointer_with_the_content_in_place() {
    let (mut robot, log) = tile(Layout::default());
    let place = placed_text(&mut robot, "Taps 0")[0];
    // The 250 point menu fits right of x 125 inside the 16 point margin.
    secondary_click(&mut robot, 125.0, 380.0);
    let copy = node(&mut robot, "Copy").target_bounds();
    assert_approx_eq(
        copy.x,
        125.0,
        0.5,
        "the menu's left edge stands at the pointer",
    );
    assert_approx_eq(
        copy.y,
        380.0 + 10.0,
        1.0,
        "Copy's row starts 10 points below the pointer",
    );
    assert_eq!(
        placed_text(&mut robot, "Taps 0"),
        [place],
        "the content stays in place and takes no tap"
    );
    assert!(log.borrow().is_empty(), "the click ran no action");
    tap_node(&mut robot, "Share");
    robot.wait_for_motion();
    assert_eq!(*log.borrow(), ["share"], "the menu's actions run");
}

#[test]
fn near_the_window_corner_a_secondary_click_opens_the_menu_up_and_to_the_left() {
    let (mut robot, _) = tile(Layout {
        alignment: Alignment::BOTTOM_END,
        ..Layout::default()
    });
    secondary_click(&mut robot, 370.0, 770.0);
    let copy = node(&mut robot, "Copy").target_bounds();
    let delete = node(&mut robot, "Delete").target_bounds();
    assert_approx_eq(
        copy.x + copy.width,
        370.0,
        0.5,
        "the menu's right edge stands at the pointer",
    );
    assert_approx_eq(
        delete.y + delete.height,
        770.0 - 10.0,
        1.0,
        "Delete's row ends 10 points above the pointer",
    );
}

#[test]
fn a_pointer_menu_that_fits_on_neither_side_keeps_inside_the_margin() {
    let (mut robot, _) = tile(Layout::default());
    // A 250 point menu fits neither right nor left of x 150 in the 400 point
    // window, so it stands against the right margin.
    secondary_click(&mut robot, 150.0, 380.0);
    let copy = node(&mut robot, "Copy").target_bounds();
    assert_approx_eq(
        copy.x + copy.width,
        400.0 - 16.0,
        0.5,
        "the menu ends at the 16 point margin",
    );
}

#[test]
fn the_menu_key_and_shift_f10_open_the_menu_below_the_focused_content() {
    for (key, modifiers) in [(Key::Menu, Modifiers::NONE), (Key::F10, Modifiers::SHIFT)] {
        let (mut robot, _) = tile(Layout::default());
        let place = placed_text(&mut robot, "Taps 0")[0];
        press_key(&mut robot, Key::Tab, "\t", Modifiers::NONE);
        assert!(focused(&mut robot).is_some(), "Tab focuses the tile");
        press_key(&mut robot, key, "", modifiers);
        let copy = node(&mut robot, "Copy").target_bounds();
        assert_approx_eq(
            copy.y,
            400.0 + TILE.height * 0.5 + 16.0 + 10.0,
            1.0,
            &format!("{key:?}: Copy's row starts 26 points below the tile"),
        );
        assert_approx_eq(
            copy.x,
            75.0,
            0.5,
            &format!("{key:?}: the menu centres under the tile"),
        );
        assert_eq!(
            placed_text(&mut robot, "Taps 0"),
            [place],
            "{key:?}: the content stays in place"
        );
    }
}

#[test]
fn the_open_menu_is_a_modal_dialog_that_takes_focus_and_gives_it_back() {
    let (mut robot, _) = tile(Layout::default());
    press_key(&mut robot, Key::Tab, "\t", Modifiers::NONE);
    let before = focused(&mut robot).expect("Tab focuses the tile");
    let open = long_press_action(&mut robot, "Photo options");
    assert!(open.invoke(), "the tile took the long press");
    robot.wait_for_motion();
    let copy = node(&mut robot, "Copy").node_id;
    let mut dialog = Vec::new();
    {
        let tree = robot.shell_mut().semantics_tree().expect("semantics");
        let modal = find_semantics_node(tree.root(), &|node| node.details().is_modal)
            .expect("readers see the open menu as a modal dialog");
        subtree_ids(modal, &mut dialog);
    }
    assert!(dialog.contains(&copy), "the dialog holds the menu's rows");
    let inside = focused(&mut robot);
    assert!(
        inside.is_some_and(|id| dialog.contains(&id)),
        "focus moves into the open menu, is on {inside:?}"
    );
    assert_eq!(shown(&mut robot, "Taps 0"), 0, "readers see only the menu");
    press_key(&mut robot, Key::Escape, "", Modifiers::NONE);
    assert_eq!(shown(&mut robot, "Copy"), 0, "Escape closes the menu");
    assert_eq!(
        focused(&mut robot),
        Some(before),
        "focus comes back to the tile"
    );
}

#[test]
fn a_secondary_press_while_the_primary_button_is_held_opens_no_menu() {
    let (mut robot, log) = tile(Layout::default());
    robot.mouse_move(200.0, 400.0);
    robot.mouse_down();
    let mut surface = robot.shell_mut().primary();
    surface.mouse_button_pressed(PointerButton::Secondary);
    surface.mouse_button_released(PointerButton::Secondary);
    robot.mouse_up();
    robot.wait_for_motion();
    assert_eq!(
        shown(&mut robot, "Copy"),
        0,
        "a secondary press that does not start the gesture opens no menu"
    );
    assert_eq!(
        placed_text(&mut robot, "Taps 1").len(),
        1,
        "the primary press clicks the tile as it would alone"
    );
    assert!(log.borrow().is_empty(), "no action ran");
}

#[test]
fn a_menu_that_fits_on_neither_side_of_the_focused_content_keeps_inside_the_window() {
    // A 700 point tall tile leaves 34 points above and below it, and the
    // menu fits on neither side.
    let (mut robot, _) = tile(Layout {
        size: Size::new(160.0, 700.0),
        ..Layout::default()
    });
    press_key(&mut robot, Key::Tab, "\t", Modifiers::NONE);
    press_key(&mut robot, Key::Menu, "", Modifiers::NONE);
    let copy = node(&mut robot, "Copy").target_bounds();
    let delete = node(&mut robot, "Delete").target_bounds();
    assert!(
        copy.y >= 16.0 && delete.y + delete.height <= 800.0 - 16.0,
        "the menu's rows keep inside the 16 point margin: Copy at {}, Delete ends at {}",
        copy.y,
        delete.y + delete.height
    );
}

// How wide the tile shows, in points. A finger that lifts early taps it.
fn tile_width(robot: &mut Robot) -> f32 {
    let tile = ["Taps 0", "Taps 1"]
        .into_iter()
        .find_map(|label| layers_over(robot, label));
    let to_window = tile.expect("the tile").to_window;
    let x = |at| to_window.map_point(Point::new(at, 0.0)).x;
    x(TILE.width) - x(0.0)
}

fn frames(robot: &mut Robot, millis: u64) {
    for _ in 0..(millis * 1_000_000).div_ceil(FRAME_NANOS) {
        robot.advance_time(FRAME_NANOS);
    }
}

// Native's tile, by milliseconds since the touch went down.
const NATIVE_GROWTH: [(u64, f32); 5] = [
    (170, 160.0),
    (302, 163.7),
    (418, 167.7),
    (585, 171.3),
    (701, 173.3),
];

#[test]
fn a_held_tile_grows_before_its_menu_opens_and_goes_on_from_there() {
    let (mut robot, _) = tile(Layout::default());
    robot.mouse_move(200.0, 400.0);
    robot.mouse_down();
    let start = robot.frame_time_nanos();
    for (at, width) in NATIVE_GROWTH {
        while robot.frame_time_nanos() - start < at * 1_000_000 {
            robot.advance_time(FRAME_NANOS);
        }
        let grown = tile_width(&mut robot);
        // Ours shows the first frame after that time.
        assert!((grown - width).abs() < 1.4, "{grown} at {at} ms");
    }
    let mut width = tile_width(&mut robot);
    for _ in 0..18 {
        robot.advance_time(FRAME_NANOS);
        let grown = tile_width(&mut robot);
        assert!(grown >= width - 0.01, "{grown} after {width}");
        width = grown;
    }
    assert!((width - 184.0).abs() < 0.8, "{width} once the menu is open");
}

#[test]
fn a_tile_goes_back_when_the_finger_leaves_before_the_menu_opens() {
    for slides in [false, true] {
        let (mut robot, _) = tile(Layout::default());
        robot.mouse_move(200.0, 400.0);
        robot.mouse_down();
        frames(&mut robot, 500);
        assert!(tile_width(&mut robot) > 168.0);
        if slides {
            slide(
                &mut robot,
                Point::new(200.0, 400.0),
                Point::new(200.0, 440.0),
            );
        } else {
            robot.mouse_up();
        }
        frames(&mut robot, 600);
        assert_eq!(tile_width(&mut robot), TILE.width);
        assert_eq!(shown(&mut robot, "Copy"), 0);
    }
}

#[test]
fn a_short_press_does_not_grow_the_tile() {
    let (mut robot, _) = tile(Layout::default());
    robot.mouse_move(200.0, 400.0);
    robot.mouse_down();
    frames(&mut robot, 150);
    robot.mouse_up();
    for _ in 0..20 {
        robot.advance_time(FRAME_NANOS);
        let to_window = layers_over(&mut robot, "Taps 1").map(|over| over.scale);
        assert!(to_window.is_none_or(|scale| (scale - 1.0).abs() < 1e-4));
    }
}

#[test]
fn a_closing_menu_takes_the_dim_and_the_lift_back_as_native_does() {
    let (mut robot, _) = tile(Layout::default());
    long_press(&mut robot, 200.0, 400.0);
    robot.mouse_move(20.0, 780.0);
    robot.mouse_down();
    robot.mouse_up();
    // Native's screen, as a share of its dim, by milliseconds since the menu
    // began to close.
    let start = robot.frame_time_nanos();
    for (at, left) in [(84, 0.5), (150, 0.19), (217, 0.07)] {
        while robot.frame_time_nanos() - start < at * 1_000_000 {
            robot.advance_time(FRAME_NANOS);
        }
        let share = (tile_width(&mut robot) - TILE.width) / 24.0;
        assert!((share - left).abs() < 0.08, "{share} after {at} ms");
    }
}

#[test]
fn a_press_grows_a_tile_whose_menu_opened_without_a_press_before() {
    let (mut robot, _) = tile(Layout::default());
    secondary_click(&mut robot, 200.0, 400.0);
    tap(&mut robot, 20.0, 780.0);
    robot.wait_for_motion();
    assert_eq!(shown(&mut robot, "Copy"), 0);
    robot.mouse_move(200.0, 400.0);
    robot.mouse_down();
    frames(&mut robot, 500);
    assert!(tile_width(&mut robot) > 168.0);
    robot.mouse_up();
    frames(&mut robot, 600);
    assert_eq!(tile_width(&mut robot), TILE.width);
    assert_eq!(
        placed_text(&mut robot, "Taps 1").len(),
        1,
        "the press still taps"
    );
}
