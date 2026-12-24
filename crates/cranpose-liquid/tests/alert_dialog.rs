// `LiquidAlertDialog` through the headless robot: it reads its title and
// message, puts the cancel action of two on the left, and runs an action and
// then the dismiss request when the action is chosen. The page under it keeps
// its scroll position when the alert closes.

use std::{cell::RefCell, rc::Rc};

use cranpose_core::{MutableState, remember, rememberMutableStateOf};
use cranpose_liquid::prelude::*;
use cranpose_testing::create_headless_robot_test;
use cranpose_ui::{
    Modifier, ScrollState, SemanticsWidgetRole, Size, TextStyle, execute_draw_commands,
    widgets::{Box, BoxSpec, Column, ColumnSpec, Spacer, Text},
};
use cranpose_ui_graphics::{Brush, Color, DrawPrimitive};

use crate::reader::{
    FRAME_NANOS, Log, Robot, boxes, capsules_at, hold, layers_over, liquid_screen, middle, node,
    nodes, spring_share, tap_node,
};

#[test]
fn an_alert_runs_the_chosen_action_and_closes() {
    let log = Rc::new(RefCell::new(Vec::<&str>::new()));
    let slot: Rc<RefCell<Option<MutableState<bool>>>> = Rc::default();
    let (record, captured) = (Rc::clone(&log), Rc::clone(&slot));
    let mut robot = create_headless_robot_test(400, 800, move || {
        let (record, captured) = (Rc::clone(&record), Rc::clone(&captured));
        LiquidTheme(LiquidThemeSpec::default(), move || {
            let open = rememberMutableStateOf(|| true);
            *captured.borrow_mut() = Some(open);
            let (delete, dismiss) = (Rc::clone(&record), Rc::clone(&record));
            LiquidAlertDialog(
                open.get(),
                move || {
                    dismiss.borrow_mut().push("dismiss");
                    open.set(false);
                },
                "Delete Photo?",
                "This photo will be deleted from all your devices.",
                move |scope| {
                    scope.action("Delete", LiquidAlertRole::Destructive, move || {
                        delete.borrow_mut().push("delete");
                    });
                    scope.action("Cancel", LiquidAlertRole::Cancel, || {});
                },
            );
        });
    });
    robot.shell_mut().set_semantics_enabled(true);
    robot.wait_for_idle();

    node(&mut robot, "Delete Photo?");
    node(
        &mut robot,
        "This photo will be deleted from all your devices.",
    );
    let (delete, cancel) = (node(&mut robot, "Delete"), node(&mut robot, "Cancel"));
    for button in [&delete, &cancel] {
        assert_eq!(button.widget_role, Some(SemanticsWidgetRole::Button));
    }
    assert!(
        cancel.layout_bounds.x < delete.layout_bounds.x,
        "the cancel action of two sits on the left"
    );

    assert!(
        robot
            .shell_mut()
            .accessibility_activate(delete.node_id, None)
    );
    robot.wait_for_motion();
    assert_eq!(*log.borrow(), ["delete", "dismiss"]);
    assert!(
        nodes(&mut robot)
            .iter()
            .all(|node| node.label.as_deref() != Some("Delete Photo?")),
        "the alert closes"
    );
    assert_eq!(slot.borrow().map(|open| open.get()), Some(false));
}

// An alert that a state shows, and what its actions ran.
fn alert() -> (Robot, MutableState<bool>, Log) {
    let slot: Rc<RefCell<Option<MutableState<bool>>>> = Rc::default();
    let captured = Rc::clone(&slot);
    let (robot, log) = liquid_screen(move |log| {
        let open = rememberMutableStateOf(|| false);
        *captured.borrow_mut() = Some(open);
        let (delete, dismiss) = (Rc::clone(log), Rc::clone(log));
        LiquidAlertDialog(
            open.get(),
            move || {
                dismiss.borrow_mut().push("dismiss");
                open.set(false);
            },
            "Delete Photo?",
            "This photo will be deleted.",
            move |scope| {
                scope.action("Delete", LiquidAlertRole::Destructive, move || {
                    delete.borrow_mut().push("delete");
                });
                scope.action("Cancel", LiquidAlertRole::Cancel, || {});
            },
        );
    });
    let open = slot.borrow().expect("a composed screen");
    (robot, open, log)
}

// The opacity of the black that dims the window.
fn dim(robot: &mut Robot) -> f32 {
    boxes(robot, |node| {
        let commands = node.node_data.modifier_slices().draw_commands();
        execute_draw_commands(commands, node.rect.size())
            .into_iter()
            .filter_map(|primitive| match primitive {
                DrawPrimitive::Rect {
                    rect,
                    brush: Brush::Solid(Color(0.0, 0.0, 0.0, alpha)),
                    ..
                } if rect.height >= 800.0 => Some(alpha),
                _ => None,
            })
            .collect()
    })
    .into_iter()
    .fold(0.0, f32::max)
}

#[test]
fn an_alert_shrinks_into_its_place_and_fades_out_where_it_stands() {
    let (mut robot, open, _) = alert();
    let response = std::f32::consts::TAU / 522.35_f32.sqrt();
    for opens in [true, false] {
        open.set(opens);
        for frame in 0..14 {
            robot.advance_time(FRAME_NANOS);
            // The first frame starts the spring.
            let Some(seconds) = (frame > 0).then(|| (frame - 1) as f32 / 60.0) else {
                continue;
            };
            let share = spring_share(1.0, response, seconds);
            let (share, scale) = match opens {
                true => (share, 1.2 - 0.2 * share),
                false => (1.0 - share, 1.0),
            };
            let dim = dim(&mut robot);
            assert!((dim - 0.2 * share).abs() < 0.005, "frame {frame}: {dim}");
            let Some(over) = layers_over(&mut robot, "Delete Photo?") else {
                assert!(share < 0.01, "frame {frame}: no card at {share}");
                continue;
            };
            assert!(
                (over.opacity - share).abs() < 0.02,
                "frame {frame}: {over:?}"
            );
            assert!((over.scale - scale).abs() < 0.01, "frame {frame}: {over:?}");
        }
        robot.wait_for_motion();
    }
    assert!(layers_over(&mut robot, "Delete Photo?").is_none());
}

#[test]
fn an_alert_on_its_way_out_runs_nothing() {
    let (mut robot, open, log) = alert();
    open.set(true);
    robot.wait_for_motion();
    let delete = middle(&mut robot, "Delete");
    tap_node(&mut robot, "Delete");
    robot.advance_time(FRAME_NANOS);
    robot.advance_time(FRAME_NANOS);
    assert!(layers_over(&mut robot, "Delete Photo?").is_some());
    robot.mouse_move(delete.x, delete.y);
    robot.mouse_down();
    robot.mouse_up();
    robot.wait_for_motion();
    assert_eq!(*log.borrow(), ["delete", "dismiss"]);
}

// The color of the capsule behind the action `label`.
fn fill(robot: &mut Robot, label: &str) -> Color {
    let at = middle(robot, label);
    capsules_at(robot, at).pop().expect("a capsule").1
}

#[test]
fn a_held_action_pales_and_the_other_keeps_its_color() {
    let (mut robot, open, _) = alert();
    open.set(true);
    robot.wait_for_motion();
    let rest = fill(&mut robot, "Cancel");
    let cancel = middle(&mut robot, "Cancel");
    hold(&mut robot, cancel.x, cancel.y, 300);
    let held = fill(&mut robot, "Cancel");
    // The capsule is black over the light face.
    assert!(held.a() < rest.a() * 0.5, "{rest:?} became {held:?}");
    assert_eq!(fill(&mut robot, "Delete"), rest);
    robot.mouse_up();
    robot.wait_for_motion();
}

// The pointer opens the alert from a button far down a scrolled page, so no
// control has focus before. The page stays where it was once the alert closes,
// also when the chosen action took its button away. The button that a screen
// reader pressed before did not open the alert, so it gets no focus either.
#[test]
fn a_page_stays_scrolled_once_its_alert_closes() {
    for choice in ["Cancel", "Delete"] {
        let slot: Rc<RefCell<Option<ScrollState>>> = Rc::default();
        let captured = Rc::clone(&slot);
        let (mut robot, _) = liquid_screen(move |_| {
            let scroll = remember(|| ScrollState::new(0.0)).with(|scroll| *scroll);
            *captured.borrow_mut() = Some(scroll);
            let open = rememberMutableStateOf(|| false);
            let deleted = rememberMutableStateOf(|| false);
            Column(
                Modifier::empty()
                    .fill_max_size()
                    .vertical_scroll(scroll, false),
                ColumnSpec::default(),
                move || {
                    page_button("Scan", || {});
                    Spacer(Modifier::empty().size(Size::new(1.0, 1200.0)));
                    if !deleted.get() {
                        page_button("Clear", move || open.set(true));
                    }
                    Spacer(Modifier::empty().size(Size::new(1.0, 1200.0)));
                },
            );
            LiquidAlertDialog(
                open.get(),
                move || open.set(false),
                "Clear the cache?",
                "Apps fill it again.",
                move |scope| {
                    scope.action("Delete", LiquidAlertRole::Destructive, move || {
                        deleted.set(true);
                    });
                    scope.action("Cancel", LiquidAlertRole::Cancel, || {});
                },
            );
        });
        let scroll = slot.borrow().expect("a composed page");
        scroll.scroll_to(900.0);
        robot.wait_for_idle();
        let scan = node(&mut robot, "Scan").node_id;
        assert!(robot.shell_mut().accessibility_activate(scan, None));
        robot.wait_for_idle();
        tap_node(&mut robot, "Clear");
        robot.wait_for_motion();
        tap_node(&mut robot, choice);
        robot.wait_for_motion();
        assert!(
            nodes(&mut robot)
                .iter()
                .all(|node| node.label.as_deref() != Some("Clear the cache?")),
            "{choice} closes the alert"
        );
        assert_eq!(scroll.value_non_reactive(), 900.0, "{choice}");
    }
}

fn page_button(label: &'static str, on_click: impl Fn() + 'static) {
    Box(
        Modifier::empty()
            .size(Size::new(200.0, 48.0))
            .clickable(move |_| on_click()),
        BoxSpec::default(),
        move || {
            Text(label, Modifier::empty(), TextStyle::default());
        },
    );
}
