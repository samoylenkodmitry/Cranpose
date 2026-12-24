use std::sync::Arc;

use cranpose_core::collections::map::HashSet;
use cranpose_render_common::layer_shadow::ShadowTurn;
use cranpose_ui::text::{AnnotatedString, TextStyle, font::FontWeight};
use cranpose_ui_graphics::{CornerRadii, Size};

use super::*;
use crate::{rounded_box::RoundedBox, scene::TextDraw, shadow::ShadowDraw};

fn text_draw() -> TextDraw {
    TextDraw {
        scale: 2.0,
        ..crate::text_draws::text_draw(
            Rect {
                x: 0.25,
                y: 0.5,
                width: 80.0,
                height: 20.0,
            },
            "72 bpm",
            TextStyle::default(),
            14.0,
            Color(1.0, 1.0, 1.0, 1.0),
        )
    }
}

fn shadow_draw() -> ShadowDraw {
    let shadow = ShadowRRect {
        bounds: Rect {
            x: 0.5,
            y: 0.25,
            width: 60.0,
            height: 30.0,
        },
        radii: [6.0; 4],
        umbra_inset: 3.0,
        distance_correction: 0.5,
        hole: None,
        turn: ShadowTurn::NONE,
    };
    ShadowDraw::elevation(shadow, Color(0.0, 0.0, 0.0, 0.3), None)
}

fn text_key(draw: TextDraw) -> u64 {
    Canonical::Text(draw).key()
}

fn shadow_key(draw: ShadowDraw) -> u64 {
    Canonical::Shadow(draw).key()
}

// Asserts every key differs from every other.
fn assert_distinct(keys: &[u64]) {
    let distinct: HashSet<u64> = keys.iter().copied().collect();
    assert_eq!(distinct.len(), keys.len(), "keys: {keys:?}");
}

#[test]
fn a_text_sprite_key_changes_with_each_setting_of_its_draw() {
    let bold = TextStyle {
        span_style: cranpose_ui::text::style::SpanStyle {
            font_weight: Some(FontWeight::BOLD),
            ..TextStyle::default().span_style
        },
        ..TextStyle::default()
    };
    // The draws share one layout, as each layout has an id of its own.
    let draw = text_draw();
    assert_eq!(text_key(draw.clone()), text_key(draw.clone()));
    assert_distinct(&[
        text_key(draw.clone()),
        text_key(TextDraw {
            rect: Rect {
                width: 81.0,
                ..draw.rect
            },
            ..draw.clone()
        }),
        text_key(TextDraw {
            snap_anchor: Some(Point::new(0.25, 0.5)),
            ..draw.clone()
        }),
        text_key(TextDraw {
            text: Arc::clone(AnnotatedString::from("73 bpm").render_string()),
            ..draw.clone()
        }),
        text_key(TextDraw {
            color: Color(1.0, 1.0, 1.0, 0.5),
            ..draw.clone()
        }),
        text_key(TextDraw {
            text_style: bold.into(),
            ..draw.clone()
        }),
        text_key(TextDraw {
            scale: 2.0,
            ..crate::text_draws::text_draw(
                Rect {
                    x: 0.25,
                    y: 0.5,
                    width: 80.0,
                    height: 20.0,
                },
                "72 bpm",
                TextStyle::default(),
                15.0,
                Color(1.0, 1.0, 1.0, 1.0),
            )
        }),
        text_key(TextDraw {
            scale: 3.0,
            ..draw.clone()
        }),
        text_key(TextDraw {
            clip: ItemClip::Rect(Rect {
                x: 0.0,
                y: 0.0,
                width: 40.0,
                height: 20.0,
            }),
            ..draw
        }),
    ]);
}

#[test]
fn a_shadow_sprite_key_changes_with_each_setting_of_its_draw() {
    let with_shadow = |change: fn(&mut ShadowRRect)| {
        let mut draw = shadow_draw();
        change(&mut draw.shape.blurred);
        shadow_key(draw)
    };
    let with_part = |part: fn(RoundedBox) -> ShadowPart| {
        let mut draw = shadow_draw();
        draw.shape.part = part(RoundedBox {
            rect: Rect::from_size(Size::new(20.0, 10.0)),
            radii: CornerRadii::uniform(4.0),
        });
        shadow_key(draw)
    };
    assert_eq!(shadow_key(shadow_draw()), shadow_key(shadow_draw()));
    assert_distinct(&[
        shadow_key(shadow_draw()),
        with_shadow(|shadow| shadow.bounds.height = 31.0),
        with_shadow(|shadow| shadow.radii[2] = 5.0),
        with_shadow(|shadow| shadow.umbra_inset = 2.0),
        with_shadow(|shadow| shadow.distance_correction = 0.25),
        with_shadow(|shadow| {
            shadow.turn = ShadowTurn { cos: 0.0, sin: 1.0 };
        }),
        with_shadow(|shadow| {
            shadow.hole = Some(ShadowHole {
                inset: 1.0,
                radius: 4.0,
            });
        }),
        with_shadow(|shadow| {
            shadow.hole = Some(ShadowHole {
                inset: 1.0,
                radius: 5.0,
            });
        }),
        shadow_key(ShadowDraw {
            snap_anchor: Some(Point::new(0.5, 0.25)),
            ..shadow_draw()
        }),
        shadow_key(ShadowDraw {
            brush: Brush::Solid(Color(0.0, 0.0, 0.0, 0.4)),
            ..shadow_draw()
        }),
        shadow_key(ShadowDraw {
            brush: Brush::vertical_gradient(vec![Color::BLACK, Color::WHITE], 0.0, 30.0),
            ..shadow_draw()
        }),
        shadow_key(ShadowDraw {
            blend_mode: BlendMode::DstOut,
            ..shadow_draw()
        }),
        with_part(ShadowPart::Outside),
        with_part(ShadowPart::LeftOf),
        shadow_key(ShadowDraw {
            clip: ItemClip::Rect(Rect {
                x: 0.0,
                y: 0.0,
                width: 30.0,
                height: 30.0,
            }),
            ..shadow_draw()
        }),
    ]);
}
