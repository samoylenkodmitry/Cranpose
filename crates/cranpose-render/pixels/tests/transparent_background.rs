use cranpose_app_shell::{AppShell, FrameUpdateResult};
use cranpose_core::location_key;
use cranpose_render_pixels::{Picture, PixelRect, PixelsRenderer};
use cranpose_ui::{Box, BoxSpec, Modifier};
use cranpose_ui_graphics::Color;

fn px(buf: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
    let off = ((y * width + x) * 4) as usize;
    [buf[off], buf[off + 1], buf[off + 2], buf[off + 3]]
}

#[test]
fn transparent_background_clears_uncovered_pixels_to_zero_and_keeps_straight_alpha() {
    let mut renderer = PixelsRenderer::new();
    renderer.set_transparent_background(true);
    assert!(renderer.transparent_background());

    let mut shell = AppShell::new_with_size_and_density(
        renderer,
        location_key!(),
        || {
            Box(
                Modifier::empty().fill_max_size(),
                BoxSpec::default(),
                || {
                    Box(
                        Modifier::empty()
                            .offset(4.0, 4.0)
                            .size_points(8.0, 8.0)
                            .background(Color::rgba(0.8, 0.4, 0.2, 0.5)),
                        BoxSpec::default(),
                        || {},
                    );
                },
            );
        },
        (16, 16),
        (16.0, 16.0),
        1.0,
    );
    let _: FrameUpdateResult = shell.update_without_frame();

    let mut picture = Picture::default();
    let mut areas = Vec::new();
    let mut frame = vec![255u8; 16 * 16 * 4];
    shell.primary().with_renderer(|r| {
        r.update_picture(&mut picture, 16, 16, 1.0, &mut areas);
        for &area in &areas {
            r.draw_picture_area_in_frame(&picture, area, &mut frame, 16);
        }
    });

    assert_eq!(px(&frame, 16, 1, 1), [0, 0, 0, 0]);
    let inside = px(&frame, 16, 6, 6);
    assert!((i16::from(inside[0]) - 204).abs() <= 2, "got {inside:?}");
    assert!((i16::from(inside[1]) - 102).abs() <= 2, "got {inside:?}");
    assert!((i16::from(inside[2]) - 51).abs() <= 2, "got {inside:?}");
    assert!((i16::from(inside[3]) - 128).abs() <= 2, "got {inside:?}");

    shell.primary().with_renderer(|r| {
        r.set_transparent_background(false);
        r.update_picture(&mut picture, 16, 16, 1.0, &mut areas);
        assert_eq!(
            areas,
            vec![PixelRect {
                x: 0,
                y: 0,
                width: 16,
                height: 16,
            }]
        );
        r.draw_picture_area(&picture, areas[0], &mut frame);
    });
    assert_eq!(px(&frame, 16, 1, 1), [18, 18, 24, 255]);
}

#[test]
fn transparent_background_unpremultiplies_full_alpha_range_accurately() {
    // Sweep representative translucent alphas across 1..=254, including 247 (0.97 frosted surfaces).
    const ALPHAS: [u8; 10] = [1, 2, 17, 64, 127, 128, 191, 240, 247, 254];
    let width = u32::try_from(ALPHAS.len() * 4).unwrap();
    let height = 4u32;

    let mut renderer = PixelsRenderer::new();
    renderer.set_transparent_background(true);
    let mut shell = AppShell::new_with_size_and_density(
        renderer,
        location_key!(),
        || {
            Box(
                Modifier::empty().fill_max_size(),
                BoxSpec::default(),
                || {
                    for (idx, &a) in ALPHAS.iter().enumerate() {
                        let color = Color::rgba(
                            220.0 / 255.0,
                            130.0 / 255.0,
                            45.0 / 255.0,
                            f32::from(a) / 255.0,
                        );
                        Box(
                            Modifier::empty()
                                .offset((idx * 4) as f32, 0.0)
                                .size_points(4.0, 4.0)
                                .background(color),
                            BoxSpec::default(),
                            || {},
                        );
                    }
                },
            );
        },
        (width, height),
        (width as f32, height as f32),
        1.0,
    );
    let _: FrameUpdateResult = shell.update_without_frame();

    let mut frame = vec![0u8; (width * height * 4) as usize];
    shell
        .primary()
        .with_renderer(|r| r.draw_scaled(&mut frame, width, height, 1.0));

    for (idx, &a) in ALPHAS.iter().enumerate() {
        let got = px(&frame, width, u32::try_from(idx * 4 + 2).unwrap(), 2);
        assert_eq!(got[3], a, "alpha mismatch at idx={idx}");
        // Verify straight-alpha channels match premultiplied-then-unpremultiplied reference rounding.
        let expected_c = |straight: u8| -> u8 {
            let premul = (u32::from(straight) * u32::from(a) + 127) / 255;
            ((premul * 255 + u32::from(a) / 2) / u32::from(a)).min(255) as u8
        };
        for (ch, orig) in [220u8, 130, 45].into_iter().enumerate() {
            let exp = expected_c(orig);
            assert!(
                (i16::from(got[ch]) - i16::from(exp)).abs() <= 1,
                "alpha={a} ch={ch} got={} exp={exp} pixel={got:?}",
                got[ch]
            );
        }
    }
}
