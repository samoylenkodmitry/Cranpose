// The checks of a mirrored layer, run through the pixels renderer.

#[path = "../../common/tests/support/lit_card.rs"]
mod lit_card;
#[path = "../../common/tests/support/mirrored_card.rs"]
mod mirrored_card;

use cranpose_app_shell::AppShell;
use cranpose_render_pixels::PixelsRenderer;

fn picture(shell: &mut AppShell<PixelsRenderer>, width: u32, height: u32) -> Vec<u8> {
    let mut frame = vec![0u8; (width * height * 4) as usize];
    shell
        .primary()
        .with_renderer(|renderer| renderer.draw(&mut frame, width, height));
    frame
}

#[test]
fn a_mirrored_layer_draws_and_hits_the_other_way_round() {
    mirrored_card::mirrored_layer_draws_and_hits_the_other_way_round(
        PixelsRenderer::new(),
        |shell| picture(shell, mirrored_card::WIDTH, mirrored_card::HEIGHT),
    );
}

#[test]
fn a_card_in_a_mirrored_layer_casts_its_shadow_away_from_the_light() {
    lit_card::mirrored_card_casts_its_shadow_away_from_the_light(PixelsRenderer::new(), |shell| {
        picture(shell, lit_card::WIDTH, lit_card::HEIGHT)
    });
}
