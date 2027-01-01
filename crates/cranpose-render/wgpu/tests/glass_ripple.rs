// Waves on the outline of a glass: they stay within its shape, a turn of the
// phase closes them, and they draw the same bytes with the folded pipeline of
// the material as with the general one.

use std::f32::consts::TAU;

use cranpose_liquid::{Glass, GlassDynamics, GlassRipple, GlassSlosh};
use support::{page::*, striped_glass::*};

use crate::support;

#[derive(Clone, Copy, PartialEq)]
enum Finger {
    Away,
    Down,
}

#[composable]
fn GlassPage(ripple: Option<GlassRipple>, finger: Finger) {
    let dynamics = GlassDynamics {
        ripple,
        touch: (finger == Finger::Down).then_some((60.0, 40.0, 1.0)),
        ..GlassDynamics::default()
    };
    StripedGlassPage(card(Glass::regular()), dynamics);
}

fn waves(height_dp: f32, phase: f32) -> Option<GlassRipple> {
    Some(GlassRipple {
        height_dp,
        length_dp: 90.0,
        phase,
        drop: 0.0,
        seed: 0.0,
        slosh: GlassSlosh::default(),
    })
}

#[composable]
fn PlainPage() {
    GlassPage(None, Finger::Away);
}

#[composable]
fn FlatPage() {
    GlassPage(waves(0.0, 1.0), Finger::Away);
}

#[composable]
fn WavyPage() {
    GlassPage(waves(6.0, 1.0), Finger::Away);
}

#[composable]
fn LaterPage() {
    GlassPage(waves(6.0, 2.5), Finger::Away);
}

#[composable]
fn NextTurnPage() {
    GlassPage(waves(6.0, 1.0 + TAU), Finger::Away);
}

#[composable]
fn DropPage() {
    let ripple = waves(6.0, 1.0).map(|waves| GlassRipple { drop: 1.0, ..waves });
    GlassPage(ripple, Finger::Away);
}

fn sloshing(offset: (f32, f32), speed: (f32, f32)) -> Option<GlassRipple> {
    waves(6.0, 1.0).map(|waves| GlassRipple {
        drop: 1.0,
        slosh: GlassSlosh { offset, speed },
        ..waves
    })
}

#[composable]
fn CarriedPage() {
    GlassPage(sloshing((0.0, 0.8), (0.2, -0.5)), Finger::Away);
}

#[composable]
fn CarriedAsidePage() {
    GlassPage(sloshing((-0.7, 0.0), (0.0, 0.0)), Finger::Away);
}

#[composable]
fn FarCarriedPage() {
    GlassPage(sloshing((40.0, -90.0), (70.0, 30.0)), Finger::Away);
}

#[composable]
fn TouchedPage() {
    GlassPage(waves(6.0, 1.0), Finger::Down);
}

#[test]
fn the_waves_move_the_outline_and_stay_within_the_shape() {
    let [left, top, width, height] = NODE;
    for (one, other) in [
        (PlainPage as fn(), WavyPage as fn()),
        (WavyPage, LaterPage),
        (WavyPage, DropPage),
    ] {
        let Some((one, other)) = capture_both(one, other) else {
            return;
        };
        let moved = changes(&one, &other);
        assert!(moved.len() > 400, "{} pixels moved", moved.len());
        let outside = moved.iter().find(|(x, y, _)| {
            *x < left - 1.0 || *x > left + width || *y < top - 1.0 || *y > top + height
        });
        assert_eq!(outside, None, "the backdrop beside the glass stays");
    }
}

#[test]
fn water_that_is_carried_swells_past_its_shape_by_the_height_of_its_waves_at_most() {
    let [left, top, width, height] = NODE;
    // The drop is 6 dp high and a pixel at its edge takes light from the next one.
    const REACH: f32 = 6.0 + 2.0;
    for carried in [CarriedPage as fn(), CarriedAsidePage, FarCarriedPage] {
        let Some((still, carried)) = capture_both(DropPage, carried) else {
            return;
        };
        let moved = changes(&still, &carried);
        assert!(moved.len() > 400, "{} pixels moved", moved.len());
        let outside = moved.iter().find(|(x, y, _)| {
            *x < left - REACH
                || *x > left + width + REACH
                || *y < top - REACH
                || *y > top + height + REACH
        });
        assert_eq!(outside, None, "the water stays near its shape");
    }
}

#[test]
fn a_glass_without_height_in_its_waves_is_the_plain_glass() {
    let Some((plain, flat)) = capture_both(PlainPage, FlatPage) else {
        return;
    };
    assert_eq!(plain.pixels, flat.pixels);
}

#[test]
fn a_turn_of_the_phase_brings_the_waves_back() {
    let Some((wavy, next)) = capture_both(WavyPage, NextTurnPage) else {
        return;
    };
    support::assert_bytes_within(
        "waves and the same waves a turn later",
        FRAME.0,
        &wavy.pixels,
        &next.pixels,
        2,
    );
}

#[test]
fn wavy_glass_draws_the_same_with_its_own_pipeline_and_the_general_one() {
    for (page, what) in [
        (WavyPage as fn(), "wavy glass"),
        (TouchedPage, "wavy glass under a finger"),
        (DropPage, "a drop"),
        (CarriedPage, "a drop that is carried"),
    ] {
        assert_general_pipeline_matches(page, what);
    }
}
