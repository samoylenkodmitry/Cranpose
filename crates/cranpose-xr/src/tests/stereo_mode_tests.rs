use super::*;

fn views(mode: StereoMode, size: (u32, u32), source_rect: Option<[f32; 4]>) -> Vec<EyeView> {
    mode.views(size, source_rect).collect()
}

fn view(eye: Eye, offset: [u32; 2], extent: [u32; 2]) -> EyeView {
    EyeView {
        eye,
        offset,
        extent,
    }
}

#[test]
fn mono_shows_the_whole_picture_to_both_eyes() {
    assert_eq!(
        views(StereoMode::Mono, (1280, 720), None),
        [view(Eye::Both, [0, 0], [1280, 720])]
    );
}

#[test]
fn side_by_side_gives_the_left_half_to_the_left_eye() {
    assert_eq!(
        views(StereoMode::SideBySide, (1281, 720), None),
        [
            view(Eye::Left, [0, 0], [640, 720]),
            view(Eye::Right, [640, 0], [640, 720]),
        ]
    );
}

#[test]
fn top_bottom_gives_the_top_half_to_the_left_eye() {
    assert_eq!(
        views(StereoMode::TopBottom, (1280, 720), None),
        [
            view(Eye::Left, [0, 0], [1280, 360]),
            view(Eye::Right, [0, 360], [1280, 360]),
        ]
    );
}

#[test]
fn source_rect_crops_mono_and_stereo_eye_views() {
    assert_eq!(
        views(
            StereoMode::Mono,
            (2400, 1350),
            Some([0.25, 0.25, 0.75, 0.75])
        ),
        [view(Eye::Both, [600, 338], [1200, 675])]
    );
    assert_eq!(
        views(
            StereoMode::SideBySide,
            (1280, 720),
            Some([0.5, 0.0, 1.0, 1.0])
        ),
        [
            view(Eye::Left, [320, 0], [320, 720]),
            view(Eye::Right, [960, 0], [320, 720]),
        ]
    );
    assert_eq!(
        views(
            StereoMode::TopBottom,
            (1280, 720),
            Some([0.0, 0.25, 0.5, 0.75])
        ),
        [
            view(Eye::Left, [0, 90], [640, 180]),
            view(Eye::Right, [0, 450], [640, 180]),
        ]
    );
}

#[test]
fn source_rect_clamps_out_of_range_degenerate_and_non_finite_rects() {
    assert_eq!(
        views(StereoMode::Mono, (1000, 500), Some([-0.5, -0.5, 1.5, 1.5])),
        [view(Eye::Both, [0, 0], [1000, 500])]
    );
    // A zero-area crop at the far edge stays in bounds with a 1x1 extent.
    assert_eq!(
        views(StereoMode::Mono, (1000, 500), Some([1.0, 1.0, 1.0, 1.0])),
        [view(Eye::Both, [999, 499], [1, 1])]
    );
    // Inverted bounds clamp to a 1x1 extent at the start corner.
    assert_eq!(
        views(StereoMode::Mono, (1000, 500), Some([0.6, 0.4, 0.2, 0.1])),
        [view(Eye::Both, [600, 200], [1, 1])]
    );
    // Non-finite inputs fall back to the full picture.
    assert_eq!(
        views(
            StereoMode::Mono,
            (1000, 500),
            Some([f32::NAN, 0.0, 1.0, 1.0])
        ),
        [view(Eye::Both, [0, 0], [1000, 500])]
    );
}
