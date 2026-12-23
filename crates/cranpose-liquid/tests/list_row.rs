// `LiquidListRow` through the headless robot: rows are 52 points tall, their
// content sits in the middle of that height and 20 points in from the sides,
// or 16 in a narrow list, and the separator runs along the bottom between the
// margins of a plain list or of a section.

use cranpose_liquid::prelude::*;
use cranpose_testing::robot_assertions::assert_approx_eq;
use cranpose_ui::{
    LayoutBox, Modifier, execute_draw_commands,
    widgets::{Box, BoxSpec, Column, ColumnSpec},
};
use cranpose_ui_graphics::{DrawPrimitive, Rect};

use crate::reader::{Robot, liquid_screen, node, tap};

const EXACT: f32 = 0.01;
const TITLES: [&str; 3] = ["First", "Second", "Third"];

// Three rows with separators, each holding a block 30 by `height` points, in
// a list `width` points wide at the top left of the window.
fn rows(width: f32, height: f32, section: bool) -> (Robot, crate::reader::Log) {
    liquid_screen(move |log| {
        let log = log.clone();
        let list = move || {
            for title in TITLES {
                let log = log.clone();
                LiquidListRow(
                    Modifier::empty(),
                    LiquidListRowSpec::default().with_separator(true),
                    move || log.borrow_mut().push(title),
                    move || {
                        Box(
                            Modifier::empty()
                                .size_points(30.0, height)
                                .content_description(format!("{title} block")),
                            BoxSpec::default(),
                            || {},
                        );
                    },
                );
            }
        };
        let place = Modifier::empty().width(width);
        if section {
            LiquidListSection(place, "", list);
        } else {
            Column(place, ColumnSpec::default(), list);
        }
    })
}

// The rectangles 1 point tall that the screen draws, in window points.
fn separators(robot: &mut Robot) -> Vec<Rect> {
    fn collect(node: &LayoutBox, found: &mut Vec<Rect>) {
        let commands = node.node_data.modifier_slices().draw_commands();
        for primitive in execute_draw_commands(commands, node.rect.size()) {
            if let DrawPrimitive::Rect { rect, .. } = primitive
                && rect.height == 1.0
            {
                found.push(Rect {
                    x: node.rect.x + rect.x,
                    y: node.rect.y + rect.y,
                    ..rect
                });
            }
        }
        for child in &node.children {
            collect(child, found);
        }
    }
    robot.shell_mut().with_layout_tree(|tree| {
        let mut found = Vec::new();
        collect(tree.expect("a laid out screen").root(), &mut found);
        found
    })
}

fn block(robot: &mut Robot, title: &str) -> Rect {
    let bounds = node(robot, &format!("{title} block")).layout_bounds;
    Rect {
        x: bounds.x,
        y: bounds.y,
        width: bounds.width,
        height: bounds.height,
    }
}

#[test]
fn rows_stand_52_points_apart_with_their_content_in_the_middle() {
    let (mut robot, log) = rows(400.0, 20.0, false);
    for (index, title) in TITLES.into_iter().enumerate() {
        let middle = 52.0 * index as f32 + 26.0;
        let block = block(&mut robot, title);
        assert_approx_eq(block.y + block.height * 0.5, middle, EXACT, title);
        assert_approx_eq(block.x, 20.0, EXACT, title);
        tap(&mut robot, 390.0, middle);
    }
    assert_eq!(
        *log.borrow(),
        TITLES,
        "a row takes taps over its whole width"
    );
}

#[test]
fn a_row_grows_with_content_taller_than_a_line() {
    let (mut robot, _) = rows(400.0, 60.0, false);
    let (first, second) = (block(&mut robot, "First"), block(&mut robot, "Second"));
    assert_approx_eq(first.y, 12.0, EXACT, "12 points above the content");
    assert_approx_eq(second.y - first.y, 84.0, EXACT, "and 12 points below it");
}

#[test]
fn separators_run_between_the_margins_of_each_list() {
    for (width, section, left, right) in [
        (400.0, false, 20.0, 384.0),
        (400.0, true, 20.0, 380.0),
        (300.0, false, 16.0, 292.0),
    ] {
        let (mut robot, _) = rows(width, 20.0, section);
        let case = format!("{width} points wide, in a section: {section}");
        assert_approx_eq(block(&mut robot, "First").x, left, EXACT, &case);
        let lines = separators(&mut robot);
        assert_eq!(lines.len(), 3, "{case}");
        for (index, line) in lines.into_iter().enumerate() {
            assert_approx_eq(line.y, 52.0 * index as f32 + 51.0, EXACT, &case);
            assert_approx_eq(line.x, left, EXACT, &case);
            assert_approx_eq(line.x + line.width, right, EXACT, &case);
        }
    }
}
