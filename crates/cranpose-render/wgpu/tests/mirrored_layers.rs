// The checks of a mirrored layer, run through the wgpu renderer.

#[path = "../../common/tests/support/lit_card.rs"]
mod lit_card;
#[path = "../../common/tests/support/mirrored_card.rs"]
mod mirrored_card;
#[path = "../../common/tests/support/turned_card.rs"]
mod turned_card;

use cranpose_app_shell::AppShell;
use cranpose_render_wgpu::WgpuRenderer;
use turned_card::Content;

use crate::support;

fn picture(shell: &mut AppShell<WgpuRenderer>, width: u32, height: u32) -> Vec<u8> {
    let frame = shell.renderer().capture_frame(width, height);
    frame.expect("the card draws a frame").pixels
}

#[test]
fn a_mirrored_layer_draws_and_hits_the_other_way_round() {
    let (_lock, renderer) = support::headless_renderer_parts().expect("headless renderer");
    mirrored_card::mirrored_layer_draws_and_hits_the_other_way_round(renderer, |shell| {
        picture(shell, mirrored_card::WIDTH, mirrored_card::HEIGHT)
    });
}

#[test]
fn a_card_in_a_mirrored_layer_casts_its_shadow_away_from_the_light() {
    let (_lock, renderer) = support::headless_renderer_parts().expect("headless renderer");
    lit_card::mirrored_card_casts_its_shadow_away_from_the_light(renderer, |shell| {
        picture(shell, lit_card::WIDTH, lit_card::HEIGHT)
    });
}

#[test]
fn a_card_turned_by_its_own_layer_turns_its_corners_and_its_shadow() {
    for content in [Content::RoundFill, Content::SquareFill] {
        let (_lock, renderer) = support::headless_renderer_parts().expect("headless renderer");
        turned_card::turned_card_looks_as_in_a_turned_layer(renderer, content, |shell| {
            picture(shell, turned_card::WIDTH, turned_card::HEIGHT)
        });
    }
}

#[test]
fn a_page_cuts_the_shadow_of_a_turned_card() {
    let (_lock, renderer) = support::headless_renderer_parts().expect("headless renderer");
    turned_card::a_page_cuts_the_turned_card_and_its_shadow(renderer, |shell| {
        picture(shell, turned_card::WIDTH, turned_card::HEIGHT)
    });
}

#[test]
fn a_turned_card_with_round_corners_takes_no_surface() {
    let turned = turned_card::Turned {
        scale: (1.0, 1.0),
        turn: 30.0,
        by: turned_card::Turner::Card,
        page: turned_card::WIDTH as f32,
    };
    for content in [Content::RoundFill, Content::SquareFill] {
        let (_lock, renderer) = support::headless_renderer_parts().expect("headless renderer");
        let (mut shell, _) = turned_card::window(renderer, content, turned);
        picture(&mut shell, turned_card::WIDTH, turned_card::HEIGHT);
        let stats = shell.renderer().last_frame_stats().expect("frame stats");
        assert_eq!(stats.offscreen_acquires, 0, "{content:?}: {stats:?}");
    }
}
