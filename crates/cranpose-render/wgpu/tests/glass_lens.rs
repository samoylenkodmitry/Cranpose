// The lens of a drop: it draws within the glass and its shade, two drops with other seeds have
// other outlines, a finger elsewhere in the window moves its light, and it draws the same bytes
// with the folded pipeline of the material as with the general one.

use cranpose_liquid::{Glass, GlassDynamics, GlassLean, GlassLens, GlassRipple, GlassSlosh};
use support::{page::*, striped_glass::*};

use crate::support;

// The shade of a drop fades out within this many dp of its outline.
const SHADE: f32 = 9.0;
const LENS: GlassLens = GlassLens {
    width_dp: 9.0,
    thickness_dp: 15.0,
    bulge: 0.5,
    shine: 1.0,
    calm: 0.5,
};

#[composable]
fn DropPage(lens: Option<GlassLens>, seed: f32, lean: Option<GlassLean>) {
    let glass = Glass {
        lens,
        ..Glass::clear()
    };
    let dynamics = GlassDynamics {
        ripple: Some(GlassRipple {
            height_dp: 9.0,
            length_dp: 90.0,
            phase: 1.0,
            drop: 1.0,
            seed,
            slosh: GlassSlosh::default(),
        }),
        lean,
        ..GlassDynamics::default()
    };
    StripedGlassPage(card(glass), dynamics);
}

#[composable]
fn PlainPage() {
    DropPage(None, 0.2, None);
}

#[composable]
fn LensPage() {
    DropPage(Some(LENS), 0.2, None);
}

#[composable]
fn OtherSeedPage() {
    DropPage(Some(LENS), 0.7, None);
}

// A finger above the glass, `along` of the way from its left to its right end.
#[composable]
fn FingerAt(along: f32) {
    let [left, top, width, _] = NODE;
    let lean = GlassLean {
        finger: (left + width * along, top - 20.0),
        strength: 1.0,
        press: 1.0,
    };
    DropPage(Some(LENS), 0.2, Some(lean));
}

#[composable]
fn FingerPage() {
    FingerAt(0.5);
}

#[composable]
fn LeftFingerPage() {
    FingerAt(0.0);
}

#[composable]
fn RightFingerPage() {
    FingerAt(1.0);
}

#[test]
fn the_lens_stays_within_the_glass_and_its_shade() {
    let Some((plain, lens)) = capture_both(PlainPage, LensPage) else {
        return;
    };
    let [left, top, width, height] = NODE;
    let changed = changes(&plain, &lens);
    assert!(changed.len() > 400, "{} pixels changed", changed.len());
    let outside = changed.iter().find(|(x, y, _)| {
        *x < left - SHADE
            || *y < top - SHADE
            || *x > left + width + SHADE
            || *y > top + height + SHADE
    });
    assert_eq!(outside, None, "the page around the glass stays");
}

#[test]
fn a_seed_and_a_finger_change_a_drop() {
    for other in [OtherSeedPage as fn(), FingerPage] {
        let Some((drop, other)) = capture_both(LensPage, other) else {
            return;
        };
        let changed = changes(&drop, &other);
        assert!(changed.len() > 100, "{} pixels changed", changed.len());
    }
}

#[test]
fn a_drop_turns_its_light_to_the_side_of_the_finger() {
    let Some((left, right)) = capture_both(LeftFingerPage, RightFingerPage) else {
        return;
    };
    let middle = NODE[0] + NODE[2] / 2.0;
    let (mut on_left, mut on_right) = (0, 0);
    for (x, _, brighter) in changes(&left, &right) {
        if x < middle {
            on_left += brighter;
        } else {
            on_right += brighter;
        }
    }
    assert!(
        on_left < 0 && on_right > 0,
        "a finger that goes right takes the light along: {on_left} left, {on_right} right"
    );
}

#[test]
fn a_drop_draws_the_same_with_its_own_pipeline_and_the_general_one() {
    for (page, what) in [
        (LensPage as fn(), "a drop"),
        (FingerPage, "a drop under a finger"),
    ] {
        assert_general_pipeline_matches(page, what);
    }
}
