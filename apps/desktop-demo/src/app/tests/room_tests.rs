use cranpose_testing::robot::{RobotTestRule, TestRenderer};
use cranpose_ui::{LayoutBox, Rect};

use super::RoomTab;

const FRAME_NANOS: u64 = 16_666_667;

fn boxes(robot: &mut RobotTestRule<TestRenderer>) -> Vec<Rect> {
    fn collect(laid: &LayoutBox, rects: &mut Vec<Rect>) {
        rects.push(laid.rect);
        for child in &laid.children {
            collect(child, rects);
        }
    }
    let mut rects = Vec::new();
    robot.shell_mut().with_layout_tree(|tree| {
        collect(tree.expect("the room is laid out").root(), &mut rects);
    });
    rects
}

// The boxes that the first frame of the room lays out in a window of this
// size. Those of the later frames are the same.
fn boxes_from_the_first_frame(width: u32, height: u32) -> usize {
    let mut robot = RobotTestRule::new(width, height, TestRenderer::default(), RoomTab);
    robot.advance_time(FRAME_NANOS);
    let first = boxes(&mut robot);
    for _ in 0..4 {
        robot.advance_time(FRAME_NANOS);
    }
    assert_eq!(
        first,
        boxes(&mut robot),
        "in a window of {width} by {height}"
    );
    first.len()
}

#[test]
fn the_rooms_first_frame_holds_the_walls_controls_only_where_they_fit() {
    let portrait = boxes_from_the_first_frame(360, 720);
    let landscape = boxes_from_the_first_frame(1280, 800);
    assert!(
        landscape > portrait,
        "a wide wall holds controls under its text: {landscape} boxes, {portrait} in portrait"
    );
}
