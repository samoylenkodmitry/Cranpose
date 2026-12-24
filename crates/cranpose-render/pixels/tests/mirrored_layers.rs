// The checks of a mirrored layer, run through the pixels renderer.

#[path = "../../common/tests/support/mirrored_card.rs"]
mod mirrored_card;

use cranpose_render_pixels::PixelsRenderer;
use mirrored_card::{HEIGHT, WIDTH};

#[test]
fn a_mirrored_layer_draws_and_hits_the_other_way_round() {
    mirrored_card::mirrored_layer_draws_and_hits_the_other_way_round(
        PixelsRenderer::new(),
        |shell| {
            let mut frame = vec![0u8; (WIDTH * HEIGHT * 4) as usize];
            shell
                .primary()
                .with_renderer(|renderer| renderer.draw(&mut frame, WIDTH, HEIGHT));
            frame
        },
    );
}
