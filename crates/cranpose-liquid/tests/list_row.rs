// `LiquidListRow` through the headless robot: rows are 52 points tall, their
// content sits in the middle of that height and 20 points in from the sides,
// or 16 in a narrow list, and the separator runs along the bottom between the
// margins of a plain list or of a section.

use std::rc::Rc;

use cranpose_liquid::prelude::*;
use cranpose_testing::robot_assertions::assert_approx_eq;
use cranpose_ui::{
    LayoutBox, Modifier, execute_draw_commands,
    widgets::{Box, BoxSpec, Column, ColumnSpec},
};
use cranpose_ui_graphics::{DrawPrimitive, Rect, RoundedCornerShape};

use crate::reader::{Robot, liquid_screen, tap};

const EXACT: f32 = 0.01;
const TITLES: [&str; 3] = ["First", "Second", "Third"];
const BLOCK_WIDTH: f32 = 30.0;

// Three rows with separators, each holding a block `height` points tall, in a
// list `width` points wide at the top left of the window.
fn rows(width: f32, height: f32, section: bool) -> (Robot, crate::reader::Log) {
    liquid_screen(move |log| {
        let log = Rc::clone(log);
        let list = move || {
            for title in TITLES {
                let log = Rc::clone(&log);
                LiquidListRow(
                    Modifier::empty(),
                    LiquidListRowSpec::default().with_separator(true),
                    move || log.borrow_mut().push(title),
                    move || {
                        Box(
                            Modifier::empty().size_points(BLOCK_WIDTH, height),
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

// Every laid out box of the screen, a parent before its children.
fn boxes<T>(robot: &mut Robot, mut found: impl FnMut(&LayoutBox) -> Vec<T>) -> Vec<T> {
    fn visit<T>(node: &LayoutBox, found: &mut dyn FnMut(&LayoutBox) -> Vec<T>, all: &mut Vec<T>) {
        all.extend(found(node));
        for child in &node.children {
            visit(child, found, all);
        }
    }
    robot.shell_mut().with_layout_tree(|tree| {
        let mut all = Vec::new();
        visit(
            tree.expect("a laid out screen").root(),
            &mut found,
            &mut all,
        );
        all
    })
}

// The rectangles 1 point tall that the screen draws, in window points.
fn separators(robot: &mut Robot) -> Vec<Rect> {
    boxes(robot, |node| {
        let commands = node.node_data.modifier_slices().draw_commands();
        execute_draw_commands(commands, node.rect.size())
            .into_iter()
            .filter_map(|primitive| match primitive {
                DrawPrimitive::Rect { rect, .. } if rect.height == 1.0 => Some(Rect {
                    x: node.rect.x + rect.x,
                    y: node.rect.y + rect.y,
                    ..rect
                }),
                _ => None,
            })
            .collect()
    })
}

// The blocks in the rows, from the first row.
fn blocks(robot: &mut Robot) -> Vec<Rect> {
    let found = boxes(robot, |node| {
        (node.rect.width == BLOCK_WIDTH)
            .then_some(node.rect)
            .into_iter()
            .collect()
    });
    assert_eq!(found.len(), TITLES.len());
    found
}

#[test]
fn rows_stand_52_points_apart_with_their_content_in_the_middle() {
    let (mut robot, log) = rows(400.0, 20.0, false);
    let blocks = blocks(&mut robot);
    for (index, (title, block)) in TITLES.into_iter().zip(blocks).enumerate() {
        let middle = 52.0 * index as f32 + 26.0;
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
    let blocks = blocks(&mut robot);
    assert_approx_eq(blocks[0].y, 12.0, EXACT, "12 points above the content");
    let pitch = blocks[1].y - blocks[0].y;
    assert_approx_eq(pitch, 84.0, EXACT, "and 12 points below it");
}

#[test]
fn separators_run_between_the_margins_of_each_list() {
    for (width, section, left, right) in [
        (400.0, false, 20.0, 384.0),
        (400.0, true, 20.0, 380.0),
        (392.0, false, 20.0, 380.0),
        (380.0, false, 20.0, 372.0),
        (300.0, false, 16.0, 292.0),
    ] {
        let (mut robot, _) = rows(width, 20.0, section);
        let case = format!("{width} points wide, in a section: {section}");
        assert_approx_eq(blocks(&mut robot)[0].x, left, EXACT, &case);
        let lines = separators(&mut robot);
        assert_eq!(lines.len(), 3, "{case}");
        for (index, line) in lines.into_iter().enumerate() {
            assert_approx_eq(line.y, 52.0 * index as f32 + 51.0, EXACT, &case);
            assert_approx_eq(line.x, left, EXACT, &case);
            assert_approx_eq(line.x + line.width, right, EXACT, &case);
        }
    }
}

#[test]
fn a_section_is_a_flat_card_that_cuts_its_rows_at_its_corners() {
    let (mut robot, _) = rows(400.0, 20.0, true);
    let cards = boxes(&mut robot, |node| {
        let shape = node.node_data.modifier_slices().clip_shape();
        shape
            .map(|shape| (node.rect, shape))
            .into_iter()
            .collect::<Vec<_>>()
    });
    let whole = Rect {
        x: 0.0,
        y: 0.0,
        width: 400.0,
        height: 156.0,
    };
    assert_eq!(cards, [(whole, RoundedCornerShape::uniform(26.0))]);
    let glass = boxes(&mut robot, |node| {
        let slices = node.node_data.modifier_slices();
        let layer = slices.graphics_layer();
        layer
            .filter(|layer| layer.backdrop_effect.is_some())
            .map(|_| node.rect)
            .into_iter()
            .collect()
    });
    assert_eq!(glass, [], "a section reads nothing behind it");
}
