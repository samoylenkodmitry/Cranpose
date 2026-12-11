//! A list of cards, each with an elevation shadow and a label, draws its
//! labels in one glyph draw: the shadow under each card misses the labels
//! of the cards before it, so they stay held past it. The list draws the
//! pixels of the same shadows laid down first under unshadowed cards.

use cranpose_ui::text::{SpanStyle, TextUnit};
use support::page::*;

use crate::support;

const SIZE: [u32; 2] = [160, 236];
const CARDS: usize = 5;
const ELEVATION: f32 = 4.0;

fn card_rect(index: usize) -> [f32; 4] {
    [16.0, 16.0 + index as f32 * 44.0, 128.0, 20.0]
}

#[composable]
fn Label() {
    Text(
        "card",
        rect_modifier([4.0, 4.0, 60.0, 12.0]),
        TextStyle::from_span_style(SpanStyle {
            color: Some(Color(0.05, 0.05, 0.1, 1.0)),
            font_size: TextUnit::Sp(10.0),
            ..Default::default()
        }),
    );
}

#[composable]
fn ShadowedCards() {
    FramePage(SIZE[0], SIZE[1], Color(0.92, 0.93, 0.95, 1.0), || {
        for index in 0..CARDS {
            Box(
                rect_modifier(card_rect(index))
                    .shadow(ELEVATION)
                    .background(Color::WHITE),
                BoxSpec::default(),
                || Label(),
            );
        }
    });
}

#[composable]
fn ShadowsUnderCards() {
    FramePage(SIZE[0], SIZE[1], Color(0.92, 0.93, 0.95, 1.0), || {
        for index in 0..CARDS {
            Box(
                rect_modifier(card_rect(index)).shadow(ELEVATION),
                BoxSpec::default(),
                || {},
            );
        }
        for index in 0..CARDS {
            Box(
                rect_modifier(card_rect(index)).background(Color::WHITE),
                BoxSpec::default(),
                || Label(),
            );
        }
    });
}

#[test]
fn labels_of_shadowed_cards_draw_in_one_glyph_draw() {
    let Some((list, stats)) = support::warm_app_frame(ShadowedCards, SIZE[0], SIZE[1]) else {
        return;
    };
    let Some((reference, _)) = support::warm_app_frame(ShadowsUnderCards, SIZE[0], SIZE[1]) else {
        return;
    };
    assert_eq!(
        stats.text_passes, 1,
        "every card's label joins one glyph draw past the shadows"
    );
    let differing = support::differing_pixels(SIZE[0], &list.pixels, &reference.pixels);
    assert!(
        differing.is_empty(),
        "the list draws as its shadows laid first under the cards: {}",
        support::describe_differing(&differing)
    );
}
