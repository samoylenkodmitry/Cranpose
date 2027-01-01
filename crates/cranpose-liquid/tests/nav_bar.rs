// `LiquidNavBar` at the window's top edge through the headless robot: with the
// insets of the system bars its title stands below them. The content under the
// bar fades into the page, or frosts down to a hairline under the bar.

use cranpose_core::remember;
use cranpose_liquid::prelude::*;
use cranpose_testing::robot_assertions::assert_approx_eq;
use cranpose_ui::{EdgeInsets, Modifier, ScrollState};

use crate::reader::{Robot, lines, liquid_screen, node};

const EXACT: f32 = 0.01;
const BAR: f32 = 52.0;

// A bar over content scrolled by `offset`, under a status bar `top` points
// tall.
fn bar(top: f32, offset: f32, style: LiquidScrollEdgeEffectStyle) -> Robot {
    let insets = EdgeInsets {
        top,
        ..EdgeInsets::default()
    };
    let (robot, _) = liquid_screen(move |_| {
        let scroll = remember(|| ScrollState::new(offset)).with(|state| *state);
        LiquidNavBar(
            Modifier::empty().fill_max_width(),
            LiquidNavBarSpec::new("Library")
                .with_window_insets(insets)
                .with_edge_style(style),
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
        let mut robot = bar(top, 60.0, LiquidScrollEdgeEffectStyle::Bar);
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
fn the_fade_ends_a_little_below_the_bar_without_a_hairline() {
    assert_eq!(
        LiquidNavBarSpec::new("Library").edge_style,
        LiquidScrollEdgeEffectStyle::Fade
    );
    for top in [0.0, 47.0] {
        let mut robot = bar(top, 60.0, LiquidScrollEdgeEffectStyle::Fade);
        let fades = lines(&mut robot, top + BAR + 16.0);
        assert_eq!(fades.len(), 1, "{fades:?}");
        assert_approx_eq(fades[0].y, 0.0, EXACT, "from the window's edge");
        assert_approx_eq(fades[0].width, 400.0, EXACT, "over the whole width");
        assert!(lines(&mut robot, 1.0).is_empty(), "no hairline");
    }
}

#[test]
fn content_at_rest_shows_as_it_is() {
    let mut frosted = bar(47.0, 0.0, LiquidScrollEdgeEffectStyle::Bar);
    assert!(lines(&mut frosted, 1.0).is_empty());
    let mut faded = bar(47.0, 0.0, LiquidScrollEdgeEffectStyle::Fade);
    assert!(lines(&mut faded, 47.0 + BAR + 16.0).is_empty());
}
