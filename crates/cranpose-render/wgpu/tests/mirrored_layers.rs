// The checks of a mirrored layer, run through the wgpu renderer.

#[path = "../../common/tests/support/lit_card.rs"]
mod lit_card;
#[path = "../../common/tests/support/mirrored_card.rs"]
mod mirrored_card;

use cranpose_app_shell::AppShell;
use cranpose_render_wgpu::WgpuRenderer;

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
