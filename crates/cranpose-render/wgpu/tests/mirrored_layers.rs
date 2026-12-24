// The checks of a mirrored layer, run through the wgpu renderer.

#[path = "../../common/tests/support/mirrored_card.rs"]
mod mirrored_card;

use mirrored_card::{HEIGHT, WIDTH};

use crate::support;

#[test]
fn a_mirrored_layer_draws_and_hits_the_other_way_round() {
    let (_lock, renderer) = support::headless_renderer_parts().expect("headless renderer");
    mirrored_card::mirrored_layer_draws_and_hits_the_other_way_round(renderer, |shell| {
        let frame = shell.renderer().capture_frame(WIDTH, HEIGHT);
        frame.expect("the card draws a frame").pixels
    });
}
