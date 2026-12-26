use cranpose_render_common::scene_store::BLUR_PIXEL_SLACK;
use cranpose_ui_graphics::{Rect, whole};

use super::{pixel_box::PixelBox, *};

fn reference_pixel(value: f32, most: u16) -> u16 {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "reference formula clamps to 0..=most where most fits in u16"
    )]
    {
        value.clamp(0.0, f32::from(most)) as u16
    }
}

fn reference_pixel_box(
    rect: Rect,
    scale: f32,
    margin: f32,
    viewport: (u32, u32),
) -> Option<PixelBox> {
    let most = |pixels: u32| u16::try_from(pixels).unwrap_or(u16::MAX);
    let width = most(viewport.0);
    let height = most(viewport.1);
    let x0 = reference_pixel(whole::floor(rect.x * scale - margin), width);
    let y0 = reference_pixel(whole::floor(rect.y * scale - margin), height);
    let x1 = reference_pixel(whole::ceil((rect.x + rect.width) * scale + margin), width);
    let y1 = reference_pixel(whole::ceil((rect.y + rect.height) * scale + margin), height);
    (x0 < x1 && y0 < y1).then_some(PixelBox { x0, y0, x1, y1 })
}

#[test]
fn pixel_box_matches_whole_floor_ceil_across_float_edge_cases() {
    let edges = [
        f32::NAN,
        f32::NEG_INFINITY,
        f32::INFINITY,
        -1e10,
        -1.5,
        -0.5,
        -f32::MIN_POSITIVE,
        -0.0,
        0.0,
        f32::MIN_POSITIVE,
        0.5,
        0.999_999_94,
        1.0,
        1.000_000_1,
        42.999,
        65_534.0,
        65_534.996,
        65_535.0,
        8_388_607.5,
        8_388_608.0,
        1e10,
    ];
    let viewports = [(0, 0), (1, 1), (2, 3), (100, 80), (u32::MAX, u32::MAX)];
    let scales = [0.25_f32, 1.0, 1.5, 3.0];

    for viewport in viewports {
        for scale in scales {
            let setting = TargetSetting {
                viewport,
                root_scale: scale,
                clear: wgpu::Color::TRANSPARENT,
                debug_toggles: 0,
            };
            let grid = PixelGrid::of(setting);
            let margin = 2.0 + BLUR_PIXEL_SLACK * (1.0 - scale).max(0.0);
            for &x in &edges {
                for &w in &[0.0_f32, 0.25, 1.0, 15.7, 70_000.0, f32::NAN, f32::INFINITY] {
                    let rect = Rect {
                        x,
                        y: x * 0.5,
                        width: w,
                        height: w + 0.5,
                    };
                    assert_eq!(
                        PixelBox::of(rect, grid),
                        reference_pixel_box(rect, scale, margin, viewport),
                        "rect={rect:?} scale={scale} viewport={viewport:?}"
                    );
                }
            }
        }
    }
}
