// `LiquidNavBar` at the window's top edge through the headless robot: with the
// insets of the system bars its title stands below them and its frost covers
// the content from the window's edge to a hairline under the bar.

use cranpose_core::remember;
use cranpose_liquid::prelude::*;
use cranpose_testing::robot_assertions::assert_approx_eq;
use cranpose_ui::{EdgeInsets, Modifier, ScrollState};

use crate::reader::{Robot, lines, liquid_screen, node};

const EXACT: f32 = 0.01;
const BAR: f32 = 52.0;

// A bar over content scrolled by `offset`, under a status bar `top` points
// tall.
fn bar(top: f32, offset: f32) -> Robot {
    let insets = EdgeInsets {
        top,
        ..EdgeInsets::default()
    };
    let (robot, _) = liquid_screen(move |_| {
        let scroll = remember(|| ScrollState::new(offset)).with(|state| *state);
        LiquidNavBar(
            Modifier::empty().fill_max_width(),
            LiquidNavBarSpec::new("Library").with_window_insets(insets),
            scroll,
            || {},
            || {},
        );
    });
    robot
}

#[test]
fn the_frost_runs_from_the_window_s_edge_to_a_hairline_under_the_bar() {
    for top in [0.0, 47.0] {
        let mut robot = bar(top, 60.0);
        let title = node(&mut robot, "Library").target_bounds();
        let middle = title.y + title.height * 0.5;
        assert_approx_eq(middle, top + BAR * 0.5, 1.0, "the title in the bar");
        let hairlines = lines(&mut robot, 1.0);
        assert_eq!(hairlines.len(), 1, "{hairlines:?}");
        assert_approx_eq(hairlines[0].y, top + BAR - 1.0, EXACT, "under the bar");
        assert_approx_eq(hairlines[0].width, 400.0, EXACT, "over the whole width");
    }
}

#[test]
fn content_at_rest_gets_no_frost() {
    assert!(lines(&mut bar(47.0, 0.0), 1.0).is_empty());
}
