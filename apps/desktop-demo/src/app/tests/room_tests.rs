use cranpose_testing::robot::{RobotTestRule, TestRenderer};

use super::RoomTab;

const FRAME_NANOS: u64 = 16_666_667;

#[test]
fn the_first_frame_of_the_room_shows_the_far_walls_controls_only_where_they_fit() {
    for ((width, height), fit) in [((360, 720), false), ((1280, 800), true)] {
        let mut robot = RobotTestRule::new(width, height, TestRenderer::default(), RoomTab);
        robot.advance_time(FRAME_NANOS);
        assert!(robot.find_by_text("A room of screens").exists());
        assert_eq!(
            robot.find_by_text("Volume dial").exists(),
            fit,
            "the dial in a window of {width} by {height}"
        );
    }
}
