// The lens of a drop: it draws within the glass and its shade, two drops with other seeds have
// other outlines, a finger elsewhere in the window moves its light, and it draws the same bytes
// with the folded pipeline of the material as with the general one.

use cranpose_liquid::{
    Glass, GlassDynamics, GlassLean, GlassLens, GlassRipple, GlassSlosh, LiquidModifierExt,
    LiquidShape, LiquidTheme, LiquidThemeSpec,
};
use cranpose_ui_graphics::{Brush, Rect};
use support::{
    page::*,
    page_pair::{PageRun, capture_page_pair},
    striped_glass::*,
};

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

const WIDE: (u32, u32) = (720, 720);
// The page is dark down to here, and bright below.
const SHORE: f32 = 150.0;

// A panel of drop glass over most of the window.
#[composable]
fn WidePanelPage() {
    LiquidTheme(LiquidThemeSpec::default(), || {
        FramePage(WIDE.0, WIDE.1, Color::WHITE, || {
            Box(
                Modifier::empty().fill_max_size().draw_behind(|scope| {
                    let sky = Rect {
                        x: 0.0,
                        y: 0.0,
                        width: scope.size().width,
                        height: SHORE,
                    };
                    scope.draw_rect_at(sky, Brush::solid(Color::from_rgb_u8(20, 40, 80)));
                }),
                BoxSpec::default(),
                || {
                    let glass = card(Glass {
                        lens: Some(LENS),
                        ..Glass::clear()
                    });
                    Box(
                        rect_modifier([20.0, 20.0, 680.0, 680.0]).glass_effect(glass),
                        BoxSpec::default(),
                        || {},
                    );
                },
            );
        });
    });
}

#[test]
fn a_wide_panel_shows_what_lies_under_it_in_its_place() {
    let run = || PageRun {
        page: WidePanelPage,
        toggle: None,
    };
    let Some(((frame, _), _)) = capture_page_pair(WIDE, run(), run()) else {
        return;
    };
    let red = |y: u32| frame.pixels[((y * frame.width + WIDE.0 / 2) * 4) as usize];
    let between = red(80).midpoint(red(400));
    let bright = (80..400)
        .find(|y| red(*y) > between)
        .expect("the bright part");
    assert!(
        (bright as f32 - SHORE).abs() <= 3.0,
        "the shore at {SHORE} shows at {bright} through the panel"
    );
}

const ROUND: f32 = 100.0;
const GROWN: f32 = 1.3;

// A round glass of `size` at the middle of the page, drawn `growth` times larger.
#[composable]
fn RoundGlassPage(size: f32, growth: f32) {
    LiquidTheme(LiquidThemeSpec::default(), move || {
        FramePage(FRAME.0, FRAME.1, Color::WHITE, move || {
            let at = |length: u32| (length as f32 - size) * 0.5;
            let glass = Glass::regular()
                .shape(LiquidShape::RoundedRect(size * 0.5))
                .tint(Color::from_rgb_u8(20, 90, 200))
                .shadow(false)
                .no_clip();
            let dynamics = GlassDynamics {
                growth: Some(growth),
                ..GlassDynamics::default()
            };
            Box(
                rect_modifier([at(FRAME.0), at(FRAME.1), size, size])
                    .scale(growth)
                    .glass_effect_with(glass, move || dynamics.clone()),
                BoxSpec::default(),
                || {},
            );
        });
    });
}

#[composable]
fn GrownPage() {
    RoundGlassPage(ROUND, GROWN);
}

#[composable]
fn LargePage() {
    RoundGlassPage(ROUND * GROWN, 1.0);
}

#[test]
fn a_round_glass_that_grows_stays_round() {
    let Some((grown, large)) = capture_both(GrownPage, LargePage) else {
        return;
    };
    let half = ROUND * GROWN * 0.5;
    let (middle_x, middle_y) = (FRAME.0 as f32 * 0.5, FRAME.1 as f32 * 0.5);
    let corners = changes(&grown, &large)
        .into_iter()
        .filter(|(x, y, _)| (x - middle_x).hypot(y - middle_y) > half + 1.5)
        .count();
    assert_eq!(corners, 0, "glass outside the circle");
}

const BUBBLE: f32 = 60.0;
const GAP: f32 = 8.0;
const BUBBLES: usize = 8;

// A column of drops that stand as close as the bubbles of a chat.
#[composable]
fn ColumnPage() {
    LiquidTheme(LiquidThemeSpec::default(), || {
        FramePage(WIDE.0, WIDE.1, Color::WHITE, || {
            for index in 0..BUBBLES {
                let glass = Glass {
                    lens: Some(LENS),
                    ..Glass::clear()
                };
                let dynamics = GlassDynamics {
                    ripple: Some(GlassRipple {
                        height_dp: 7.0,
                        length_dp: 90.0,
                        phase: 1.0,
                        drop: 1.0,
                        seed: index as f32 / BUBBLES as f32,
                        slosh: GlassSlosh::default(),
                    }),
                    ..GlassDynamics::default()
                };
                let top = 20.0 + index as f32 * (BUBBLE + GAP);
                Box(
                    rect_modifier([40.0, top, 400.0, BUBBLE])
                        .glass_effect_with(card(glass), move || dynamics.clone()),
                    BoxSpec::default(),
                    || {},
                );
            }
        });
    });
}

#[test]
fn a_column_of_drops_reads_the_page_once() {
    let run = || PageRun {
        page: ColumnPage,
        toggle: None,
    };
    let Some(((_, stats), _)) = capture_page_pair(WIDE, run(), run()) else {
        return;
    };
    assert_eq!(stats.stages, 1, "{stats:?}");
}
