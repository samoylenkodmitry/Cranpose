use cranpose_app_shell::AppShell;
use cranpose_core::location_key;
use cranpose_ui::{
    Color, Modifier,
    widgets::{Box, BoxSpec},
};
use cranpose_ui_graphics::{
    GradientBlurDirection, GradientBlurLevels, GradientBlurProfile, GradientBlurTail,
    gradient_blur_effect,
};

use crate::support;

const FRAME_WIDTH: u32 = 640;
const FRAME_HEIGHT: u32 = 640;

fn gradient_blur_band_frame(
    transparent: bool,
    levels: GradientBlurLevels,
) -> (
    cranpose_render_wgpu::CapturedFrame,
    cranpose_render_wgpu::RenderStatsSnapshot,
) {
    let (_lock, mut renderer) = support::headless_renderer_parts().expect("headless renderer");
    renderer.set_transparent_background(transparent);
    let profile = GradientBlurProfile {
        ramp_start: 0.25,
        ramp_end: 1.0,
        levels,
    };
    let root_key = location_key(file!(), line!(), column!());
    let mut shell = AppShell::new(renderer, root_key, move || {
        let base = Modifier::empty()
            .fill_max_size()
            .background(Color(0.92, 0.94, 0.98, 1.0));
        Box(base, BoxSpec::new(), move || {
            for (x, y, w, h, color) in [
                (60.0, 24.0, 240.0, 140.0, Color(0.14, 0.36, 0.78, 1.0)),
                (320.0, 56.0, 220.0, 120.0, Color(0.86, 0.28, 0.22, 1.0)),
            ] {
                let m = Modifier::empty()
                    .offset(x, y)
                    .width(w)
                    .height(h)
                    .background(color);
                Box(m, BoxSpec::new(), || {});
            }
            let effect =
                gradient_blur_effect(24.0, 0.0, GradientBlurDirection::TopToBottom, profile);
            let band = Modifier::empty()
                .offset(40.0, 40.0)
                .width(480.0)
                .height(160.0)
                .backdrop_effect(effect);
            Box(band, BoxSpec::new(), || {});
        });
    });
    shell.set_viewport(FRAME_WIDTH as f32, FRAME_HEIGHT as f32);
    shell.set_buffer_size(FRAME_WIDTH, FRAME_HEIGHT);
    shell.update();
    let frame = shell
        .renderer()
        .capture_frame(FRAME_WIDTH, FRAME_HEIGHT)
        .expect("capture");
    let stats = shell.renderer().last_frame_stats().expect("frame stats");
    (frame, stats)
}

const TAIL: Option<GradientBlurTail> = Some(GradientBlurTail {
    radius_scale: 5.0,
    share: 0.5,
    lighten: 0.5,
});

#[test]
fn the_tail_of_a_gradient_blur_adds_no_pass_and_a_few_pixels() {
    for (without, with) in [
        (
            GradientBlurLevels::SharpAndHalf { tail: None },
            GradientBlurLevels::SharpAndHalf { tail: TAIL },
        ),
        (
            GradientBlurLevels::SharpAndWide { tail: None },
            GradientBlurLevels::SharpAndWide { tail: TAIL },
        ),
    ] {
        let (_, plain) = gradient_blur_band_frame(false, without);
        let (_, tailed) = gradient_blur_band_frame(false, with);
        assert_eq!(tailed.pass_count, plain.pass_count, "{with:?}");
        assert_eq!(tailed.blur_passes, plain.blur_passes, "{with:?}");
        assert_eq!(tailed.substrates, plain.substrates + 1, "{with:?}");
        assert_eq!(
            tailed.transient_texture_bytes, plain.transient_texture_bytes,
            "{with:?}"
        );
        assert!(
            tailed.blur_pixels > plain.blur_pixels
                && tailed.blur_pixels * 50 < plain.blur_pixels * 51,
            "{with:?}: {} against {}",
            tailed.blur_pixels,
            plain.blur_pixels
        );
    }
}

#[test]
fn in_bounds_gradient_blur_over_opaque_page_skips_capture_copy_and_keeps_bytes() {
    for (label, levels) in [
        (
            "sharp-and-half",
            GradientBlurLevels::SharpAndHalf { tail: None },
        ),
        (
            "sharp-and-wide",
            GradientBlurLevels::SharpAndWide { tail: None },
        ),
        (
            "sharp-and-half with a tail",
            GradientBlurLevels::SharpAndHalf { tail: TAIL },
        ),
        (
            "sharp-and-wide with a tail",
            GradientBlurLevels::SharpAndWide { tail: TAIL },
        ),
        ("gaussian", GradientBlurLevels::Gaussian),
    ] {
        let (direct, direct_stats) = gradient_blur_band_frame(false, levels);
        let (atlas, atlas_stats) = gradient_blur_band_frame(true, levels);
        assert_eq!(
            (direct_stats.copy_count, direct_stats.capture_fixup_passes),
            (0, 0),
            "{label}: opaque target-blended gradient blur must skip capture copy: {direct_stats:?}"
        );
        assert!(direct_stats.substrates >= 1, "{label}: {direct_stats:?}");
        assert!(
            atlas_stats.copy_count >= 1,
            "{label}: transparent base must keep capture atlas path: {atlas_stats:?}"
        );
        // Hardware premultiplied alpha blending matches shader `mix()` bit for bit on Metal float
        // tile blends; fixed-function 8-bit UNORM blend units can round by 1 LSB.
        let tolerance = u8::from(!cfg!(target_os = "macos"));
        support::assert_bytes_within(label, FRAME_WIDTH, &direct.pixels, &atlas.pixels, tolerance);
    }
}
