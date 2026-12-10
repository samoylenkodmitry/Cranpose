use cranpose_ui_graphics::{Rect, RenderEffect, effect_capture_rect};

// A layer scrolled a device pixel at a time at a density of 2.75: its
// device position carries the rounding of the logical one times the
// density, so a blur margin of whole pixels came out a hair over them at
// some positions and grew the capture by a pixel, which missed the
// backdrop cache of a card that had not changed.
#[test]
fn a_layer_scrolled_by_whole_pixels_keeps_its_capture_size() {
    let scale = 2.75;
    let blur = RenderEffect::blur(143.0);
    let sizes: Vec<(f32, f32)> = (0..64)
        .map(|step| {
            let top = (245.454_53 - step as f32 / scale) * scale;
            let visible = Rect {
                x: 18.041_246,
                y: top,
                width: 365.75,
                height: 287.75,
            };
            let capture = effect_capture_rect(&blur, visible, visible, scale);
            (capture.width, capture.height)
        })
        .collect();
    assert!(
        sizes
            .iter()
            .all(|size| *size == (365.75 + 286.0, 287.75 + 286.0)),
        "the capture of a layer that only moved changed size: {sizes:?}"
    );
}
