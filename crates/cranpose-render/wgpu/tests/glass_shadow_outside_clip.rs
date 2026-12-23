use std::sync::atomic::{AtomicBool, Ordering};

use cranpose_liquid::{
    Glass, GlassDynamics, GlassMorph, GlassSurface, LiquidModifierExt, LiquidShape, LiquidTheme,
    LiquidThemeSpec,
};
use cranpose_ui_graphics::GraphicsLayer;
use support::page::*;

use crate::support;

const FRAME_WIDTH: u32 = 320;
const FRAME_HEIGHT: u32 = 200;
const CARD: [f32; 4] = [40.0, 40.0, 240.0, 96.0];

static SHADOW: AtomicBool = AtomicBool::new(true);

#[composable]
fn ClippedGlassCardPage() {
    LiquidTheme(LiquidThemeSpec::default(), || {
        FramePage(
            FRAME_WIDTH,
            FRAME_HEIGHT,
            Color(0.82, 0.84, 0.9, 1.0),
            || {
                let glass = Glass::regular()
                    .shape(LiquidShape::RoundedRect(20.0))
                    .blur_radius(0.0)
                    .shadow(SHADOW.load(Ordering::Relaxed));
                GlassSurface(rect_modifier(CARD), glass, || {
                    Text(
                        "Shadowed card",
                        Modifier::empty().offset(18.0, 18.0),
                        TextStyle::default(),
                    );
                });
            },
        );
    });
}

fn capture(shadow: bool) -> Option<Vec<u8>> {
    SHADOW.store(shadow, Ordering::Relaxed);
    support::warm_app_frame(ClippedGlassCardPage, FRAME_WIDTH, FRAME_HEIGHT)
        .map(|(frame, _)| frame.pixels)
}

#[test]
fn a_clipped_glass_cards_drop_shadow_falls_outside_the_card() {
    let Some(with_shadow) = capture(true) else {
        return;
    };
    let without_shadow = capture(false).expect("headless WGPU init failed mid-suite");
    let (outside_differing, outside_max_delta) =
        support::difference_outside(FRAME_WIDTH, &with_shadow, &without_shadow, CARD);
    eprintln!(
        "shadow on vs off outside the card: {outside_differing} pixels differ, max delta \
         {outside_max_delta}"
    );
    assert!(
        outside_differing > 500 && outside_max_delta >= 8,
        "a drop shadow chained before the clipping glass layer must darken the page around the \
         card; {outside_differing} pixels differ outside it by at most {outside_max_delta} \
         levels, so the layer's shape clip swallowed its own shadow"
    );
}

static FADED: AtomicBool = AtomicBool::new(false);

// A card that morphs, as a popover does, in a layer as good as opaque: with an
// alpha below 1 it renders into a surface of its own.
#[composable]
fn FadedGlassCardPage() {
    LiquidTheme(LiquidThemeSpec::default(), || {
        FramePage(
            FRAME_WIDTH,
            FRAME_HEIGHT,
            Color(0.82, 0.84, 0.9, 1.0),
            || {
                let alpha = if FADED.load(Ordering::Relaxed) {
                    0.998
                } else {
                    1.0
                };
                let [_, _, width, height] = CARD;
                Box(
                    rect_modifier(CARD)
                        .graphics_layer(move || GraphicsLayer {
                            alpha,
                            ..GraphicsLayer::default()
                        })
                        .glass_effect_with(
                            Glass::regular().blur_radius(0.0).no_clip(),
                            move || GlassDynamics {
                                morph: Some(GlassMorph {
                                    node_size: (width, height),
                                    primary: (width * 0.5, height * 0.5, width, height, 20.0),
                                    ..GlassMorph::default()
                                }),
                                ..GlassDynamics::default()
                            },
                        ),
                    BoxSpec::default(),
                    || {
                        Text(
                            "Faded card",
                            Modifier::empty().offset(18.0, 18.0),
                            TextStyle::default(),
                        );
                    },
                );
            },
        );
    });
}

#[test]
fn a_glass_card_in_a_faded_layer_keeps_its_whole_shadow() {
    let capture = |faded| {
        FADED.store(faded, Ordering::Relaxed);
        support::warm_app_frame(FadedGlassCardPage, FRAME_WIDTH, FRAME_HEIGHT)
            .map(|(frame, _)| frame.pixels)
    };
    let Some(opaque) = capture(false) else {
        return;
    };
    let faded = capture(true).expect("headless WGPU init failed mid-suite");
    let differing = support::pixels_differing_beyond(FRAME_WIDTH, &opaque, &faded, 2);
    assert!(
        differing.is_empty(),
        "the surface of the faded layer cuts the shadow: {}",
        support::describe_differing(&differing)
    );
}
