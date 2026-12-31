// The second line of light inside the rim: it stays near the edge, its glints
// add light only, and it draws the same bytes with the folded pipeline of the
// material as with the general one. A glass with a key fill composes its
// output on a way of its own, so each check runs over both kinds.

use cranpose_liquid::{Glass, GlassDynamics, GlassInnerRim, GlassRipple};
use support::{page::*, striped_glass::*};

use crate::support;

const DEPTH: f32 = 5.0;
// The light ends at this many depths of the line.
const REACH: f32 = 3.2;
const LINE: GlassInnerRim = GlassInnerRim {
    depth_dp: DEPTH,
    amount: 0.8,
    angle_radians: -2.3,
    glint: 0.0,
};
const GLINTS: GlassInnerRim = GlassInnerRim {
    amount: 0.0,
    glint: 2.0,
    ..LINE
};
const UNLIT: GlassInnerRim = GlassInnerRim {
    amount: 0.0,
    ..LINE
};

#[composable]
fn RimPage(glass: Glass, inner_rim: Option<GlassInnerRim>) {
    let glass = Glass { inner_rim, ..glass };
    StripedGlassPage(card(glass), GlassDynamics::default());
}

#[composable]
fn PlainPage() {
    RimPage(Glass::regular(), None);
}

#[composable]
fn LinePage() {
    RimPage(Glass::regular(), Some(LINE));
}

#[composable]
fn GlintPage() {
    RimPage(Glass::regular(), Some(GLINTS));
}

#[composable]
fn UnlitPage() {
    RimPage(Glass::regular(), Some(UNLIT));
}

#[composable]
fn PlainClearPage() {
    RimPage(Glass::clear(), None);
}

#[composable]
fn LineClearPage() {
    RimPage(Glass::clear(), Some(LINE));
}

#[composable]
fn GlintClearPage() {
    RimPage(Glass::clear(), Some(GLINTS));
}

#[composable]
fn WavyLinePage() {
    let glass = Glass {
        inner_rim: Some(LINE),
        ..Glass::regular()
    };
    let dynamics = GlassDynamics {
        ripple: Some(GlassRipple {
            height_dp: 5.0,
            length_dp: 90.0,
            phase: 1.0,
            drop: 0.0,
        }),
        ..GlassDynamics::default()
    };
    StripedGlassPage(card(glass), dynamics);
}

#[test]
fn the_line_and_the_glints_light_the_rim_alone() {
    let [left, top, width, height] = NODE;
    for (plain, lit, glints) in [
        (PlainPage as fn(), LinePage as fn(), false),
        (PlainPage, GlintPage, true),
        (PlainClearPage, LineClearPage, false),
        (PlainClearPage, GlintClearPage, true),
    ] {
        let Some((plain, lit)) = capture_both(plain, lit) else {
            return;
        };
        let changed = changes(&plain, &lit);
        assert!(changed.len() > 400, "{} pixels changed", changed.len());
        let deep = DEPTH * REACH + 1.0;
        // The corners are round, so a place there lies closer to the edge than to the sides.
        let far = changed.iter().find(|(x, y, _)| {
            let inside = (x - left)
                .min(y - top)
                .min(left + width - x)
                .min(top + height - y);
            !(-1.0..=deep + 9.0).contains(&inside)
        });
        assert_eq!(far, None, "the middle of the glass and the page stay");
        if glints {
            let darker = changed.iter().find(|(.., light)| *light < 0);
            assert_eq!(darker, None, "a glint adds light");
        }
    }
}

#[test]
fn a_rim_without_light_is_the_plain_glass() {
    let Some((plain, unlit)) = capture_both(PlainPage, UnlitPage) else {
        return;
    };
    support::assert_bytes_within(
        "a glass and the same glass with an unlit inner rim",
        FRAME.0,
        &plain.pixels,
        &unlit.pixels,
        ROUNDING,
    );
}

#[test]
fn the_line_draws_the_same_with_its_own_pipeline_and_the_general_one() {
    for (page, what) in [
        (LinePage as fn(), "a line inside the rim"),
        (GlintClearPage, "glints on clear glass"),
        (WavyLinePage, "a line that runs with the waves"),
    ] {
        assert_general_pipeline_matches(page, what);
    }
}
