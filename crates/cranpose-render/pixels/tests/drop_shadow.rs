// Drop shadows through `Modifier::drop_shadow`: soft falloff, crisp zero-blur
// fallback, and kept-frame partial redraws matching full redraws when an
// overlapping translucent window moves or changes its shadow.

use std::{cell::RefCell, rc::Rc};

use cranpose_app_shell::AppShell;
use cranpose_core::{MutableState, location_key, rememberMutableStateOf};
use cranpose_macros::composable;
use cranpose_render_pixels::{Picture, PixelRect, PixelsRenderer, Rgb565Order};
use cranpose_ui::{Box, BoxSpec, Modifier};
use cranpose_ui_graphics::{
    Brush, Color, Dp, DpOffset, LayerShape, Point, RoundedCornerShape, Shadow, ShadowScope,
};

#[path = "support/kept_frames.rs"]
mod kept_frames;

use kept_frames::KeptFrames;

type Step = Rc<RefCell<Option<MutableState<u32>>>>;

fn pixel_at(frame: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
    let offset = (y * width + x) as usize * 4;
    [
        frame[offset],
        frame[offset + 1],
        frame[offset + 2],
        frame[offset + 3],
    ]
}

#[composable]
fn MovingTranslucentWindowScene(captured: Step) {
    let step = rememberMutableStateOf(|| 0u32);
    *captured.borrow_mut() = Some(step);
    let n = step.value();
    let dx = 28.0 + (n % 7) as f32 * 15.5;
    let dy = 20.0 + (n / 2) as f32 * 9.25;

    Box(
        Modifier::empty()
            .fill_max_size()
            .background(Color::from_rgb_u8(236, 240, 246)),
        BoxSpec::default(),
        move || {
            // Static lower window that the moving window overlaps.
            Box(
                Modifier::empty()
                    .offset(56.0, 44.0)
                    .width(96.0)
                    .height(74.0)
                    .drop_shadow(
                        LayerShape::Rounded(RoundedCornerShape::uniform(10.0)),
                        |s| {
                            s.radius = 12.0;
                            s.offset = Point::new(0.0, 6.0);
                            s.alpha = 0.35;
                        },
                    )
                    .rounded_corners(10.0)
                    .background(Color::from_rgb_u8(255, 246, 224)),
                BoxSpec::default(),
                || {},
            );

            // Moving overlapping translucent window with a wide blurred drop shadow.
            Box(
                Modifier::empty()
                    .offset(dx, dy)
                    .width(88.0)
                    .height(64.0)
                    .drop_shadow(
                        LayerShape::Rounded(RoundedCornerShape::uniform(12.0)),
                        |s| {
                            s.radius = 20.0;
                            s.offset = Point::new(4.0, 10.0);
                            s.alpha = 0.45;
                        },
                    )
                    .rounded_corners(12.0)
                    .background(Color(0.20, 0.48, 0.88, 0.65)),
                BoxSpec::default(),
                || {},
            );
        },
    );
}

#[test]
fn moving_translucent_window_with_drop_shadow_matches_full_redraw() {
    for (scale, width, height) in [(1.0f32, 240u32, 180u32), (2.0f32, 480u32, 360u32)] {
        let captured: Step = Rc::new(RefCell::new(None));
        let capture_ref = Rc::clone(&captured);
        let mut shell = AppShell::new_with_size_and_density(
            PixelsRenderer::new(),
            location_key(file!(), line!(), column!()),
            move || MovingTranslucentWindowScene(Rc::clone(&capture_ref)),
            (width, height),
            (240.0, 180.0),
            scale,
        );
        let mut frames = KeptFrames::new((width, height), scale);
        frames.check(&mut shell, (12, 1), |step| {
            captured.borrow().expect("step state initialized").set(step);
        });
    }
}

#[composable]
fn ChangingShadowScene(captured: Step) {
    let step = rememberMutableStateOf(|| 0u32);
    *captured.borrow_mut() = Some(step);
    let n = step.value();
    let (radius, alpha, offset_y) = match n % 4 {
        0 => (24.0, 0.45, 8.0),
        1 => (8.0, 0.35, 3.0),
        2 => (0.0, 0.0, 0.0),
        _ => (0.0, 0.40, 6.0),
    };

    Box(
        Modifier::empty().fill_max_size().background(Color::WHITE),
        BoxSpec::default(),
        move || {
            Box(
                Modifier::empty()
                    .offset(50.0, 40.0)
                    .width(90.0)
                    .height(60.0)
                    .drop_shadow(
                        LayerShape::Rounded(RoundedCornerShape::uniform(10.0)),
                        move |s| {
                            s.radius = radius;
                            s.alpha = alpha;
                            s.offset = Point::new(0.0, offset_y);
                        },
                    )
                    .rounded_corners(10.0)
                    .background(Color(0.95, 0.96, 0.98, 0.80)),
                BoxSpec::default(),
                || {},
            );
        },
    );
}

#[test]
fn changing_and_clearing_drop_shadow_matches_full_redraw() {
    let captured: Step = Rc::new(RefCell::new(None));
    let capture_ref = Rc::clone(&captured);
    let mut shell = AppShell::new_with_size_and_density(
        PixelsRenderer::new(),
        location_key(file!(), line!(), column!()),
        move || ChangingShadowScene(Rc::clone(&capture_ref)),
        (200, 160),
        (200.0, 160.0),
        1.0,
    );
    let mut frames = KeptFrames::new((200, 160), 1.0);
    frames.check(&mut shell, (8, 1), |step| {
        captured.borrow().expect("step state initialized").set(step);
    });
}

#[test]
fn drop_shadow_blurs_smoothly_and_zero_blur_stays_sharp() {
    let width = 180u32;
    let height = 140u32;

    let render = |blur_radius: f32| {
        let mut shell = AppShell::new_with_size_and_density(
            PixelsRenderer::new(),
            location_key(file!(), line!(), column!()),
            move || {
                Box(
                    Modifier::empty().fill_max_size().background(Color::WHITE),
                    BoxSpec::default(),
                    move || {
                        Box(
                            Modifier::empty()
                                .offset(50.0, 40.0)
                                .width(80.0)
                                .height(50.0)
                                .drop_shadow(
                                    LayerShape::Rounded(RoundedCornerShape::uniform(8.0)),
                                    move |s| {
                                        s.radius = blur_radius;
                                        s.offset = Point::new(0.0, 8.0);
                                        s.alpha = 0.50;
                                    },
                                )
                                .rounded_corners(8.0)
                                .background(Color(1.0, 1.0, 1.0, 0.50)),
                            BoxSpec::default(),
                            || {},
                        );
                    },
                );
            },
            (width, height),
            (width as f32, height as f32),
            1.0,
        );
        let mut frame = vec![0u8; (width * height * 4) as usize];
        shell.renderer().draw(&mut frame, width, height);
        frame
    };

    let blurred = render(16.0);
    // Below the shifted caster bottom (y = 98): shadow should darken near edge and taper out.
    let near = pixel_at(&blurred, width, 90, 100)[0];
    let mid = pixel_at(&blurred, width, 90, 106)[0];
    let far = pixel_at(&blurred, width, 90, 118)[0];
    assert!(
        near < mid,
        "near edge {near} should be darker than mid {mid}"
    );
    assert!(
        mid < far,
        "mid penumbra {mid} should be darker than outside {far}"
    );
    assert_eq!(
        far, 255,
        "outside blur reach must remain pure white background"
    );

    // Interior behind the 50%-alpha white caster must still show the shadow underneath.
    let interior = pixel_at(&blurred, width, 90, 70)[0];
    assert!(
        interior < 240,
        "shadow must show through translucent caster interior, got red={interior}"
    );

    // Zero blur: crisp shadow ends exactly at shifted bottom y = 98 with no blur bleed.
    let sharp = render(0.0);
    let inside_sharp = pixel_at(&sharp, width, 90, 95)[0];
    let outside_sharp = pixel_at(&sharp, width, 90, 99)[0];
    assert!(
        inside_sharp < 200,
        "zero-blur drop shadow must darken shifted rect"
    );
    assert_eq!(
        outside_sharp, 255,
        "zero-blur drop shadow must not bleed past edge"
    );
}

#[composable]
fn DropShadowOverGradient() {
    let backdrop = Brush::linear_gradient(vec![
        Color::from_rgb_u8(245, 30, 80),
        Color::from_rgb_u8(20, 190, 170),
        Color::from_rgb_u8(110, 60, 240),
    ]);
    Box(
        Modifier::empty()
            .fill_max_size()
            .draw_behind(move |scope| scope.draw_rect(backdrop.clone())),
        BoxSpec::default(),
        || {
            Box(
                Modifier::empty()
                    .offset(16.0, 12.0)
                    .width(88.0)
                    .height(60.0)
                    .drop_shadow(LayerShape::Rounded(RoundedCornerShape::uniform(8.0)), |s| {
                        s.radius = 10.0;
                        s.offset = Point::new(0.0, 4.0);
                        s.alpha = 0.45;
                    }),
                BoxSpec::default(),
                || {},
            );
        },
    );
}

#[test]
fn drop_shadow_uniform_bands_match_per_pixel_blending_in_rgba_and_rgb565() {
    let width = 120u32;
    let height = 90u32;
    let mut shell = AppShell::new_with_size_and_density(
        PixelsRenderer::new(),
        location_key(file!(), line!(), column!()),
        DropShadowOverGradient,
        (width, height),
        (width as f32, height as f32),
        1.0,
    );
    shell.update();

    let mut picture = Picture::default();
    let mut areas = Vec::new();
    let mut whole_rgba = vec![0u8; (width * height * 4) as usize];
    let mut per_pixel_rgba = vec![0u8; (width * height * 4) as usize];
    let mut whole_565 = vec![0u16; (width * height) as usize];
    let mut per_pixel_565 = vec![0u16; (width * height) as usize];
    let whole_rect = PixelRect {
        x: 0,
        y: 0,
        width,
        height,
    };
    shell.primary().with_renderer(|renderer| {
        renderer.update_picture(&mut picture, width, height, 1.0, &mut areas);
        renderer.draw_picture_area(&picture, whole_rect, &mut whole_rgba);
        renderer.draw_picture_area_rgb565(
            &picture,
            whole_rect,
            &mut whole_565,
            Rgb565Order::LittleEndian,
        );
        for y in 0..height {
            for x in 0..width {
                let area = PixelRect {
                    x,
                    y,
                    width: 1,
                    height: 1,
                };
                let mut px4 = [0u8; 4];
                renderer.draw_picture_area(&picture, area, &mut px4);
                let off4 = (y * width + x) as usize * 4;
                per_pixel_rgba[off4..off4 + 4].copy_from_slice(&px4);

                let mut px2 = [0u16; 1];
                renderer.draw_picture_area_rgb565(
                    &picture,
                    area,
                    &mut px2,
                    Rgb565Order::LittleEndian,
                );
                per_pixel_565[(y * width + x) as usize] = px2[0];
            }
        }
    });
    assert_eq!(
        whole_rgba, per_pixel_rgba,
        "RGBA8 uniform shadow band mismatch"
    );
    assert_eq!(
        whole_565, per_pixel_565,
        "RGB565 uniform shadow band mismatch"
    );
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum ShadowKind {
    Solid,
    Gradient,
    CutOut,
    Inner,
}

// One shadow of `kind` around or in a box of 60 by 40 dp at (50, 40).
#[composable]
fn OneShadow(kind: ShadowKind) {
    let shape = LayerShape::Rounded(RoundedCornerShape::uniform(8.0));
    let paint = move |scope: &mut ShadowScope| {
        scope.radius = 14.0;
        scope.alpha = 0.8;
        scope.cutout = matches!(kind, ShadowKind::CutOut);
        scope.brush = matches!(kind, ShadowKind::Gradient)
            .then(|| Brush::linear_gradient(vec![Color::BLACK, Color::BLACK]));
    };
    let shadowed = Modifier::empty()
        .offset(50.0, 40.0)
        .width(60.0)
        .height(40.0);
    let shadowed = if matches!(kind, ShadowKind::Inner) {
        shadowed.inner_shadow(shape, paint)
    } else {
        shadowed.drop_shadow(shape, paint)
    };
    Box(
        Modifier::empty().fill_max_size().background(Color::WHITE),
        BoxSpec::default(),
        move || {
            Box(shadowed.clone(), BoxSpec::default(), || {});
        },
    );
}

const PAGE: (u32, u32) = (160, 120);

// `content` on a page of `PAGE` dp, `density` pixels a dp.
fn page_pixels(density: u8, content: impl FnMut() + 'static) -> Vec<u8> {
    let (width, height) = (PAGE.0 * u32::from(density), PAGE.1 * u32::from(density));
    let scale = f32::from(density);
    let mut shell = AppShell::new_with_size_and_density(
        PixelsRenderer::new(),
        location_key(file!(), line!(), column!()),
        content,
        (width, height),
        (PAGE.0 as f32, PAGE.1 as f32),
        scale,
    );
    shell.update();
    let mut frame = vec![0u8; (width * height * 4) as usize];
    shell.primary().with_renderer(|renderer| {
        renderer.draw_scaled(&mut frame, width, height, scale);
    });
    frame
}

#[test]
fn a_shadow_in_dp_is_the_shadow_of_the_same_numbers_in_its_scope() {
    #[composable]
    fn Page(shadowed: Modifier) {
        Box(
            Modifier::empty().fill_max_size().background(Color::WHITE),
            BoxSpec::default(),
            move || {
                Box(shadowed.clone(), BoxSpec::default(), || {});
            },
        );
    }
    let shape = LayerShape::Rounded(RoundedCornerShape::uniform(8.0));
    let place = || {
        Modifier::empty()
            .offset(50.0, 40.0)
            .width(60.0)
            .height(40.0)
    };
    let shadow = || Shadow {
        radius: Dp(8.0),
        spread: Dp(2.0),
        offset: DpOffset::new(Dp(3.0), Dp(5.0)),
        ..Shadow::default()
    };
    let scope = |scope: &mut ShadowScope| {
        scope.radius = 8.0;
        scope.spread = 2.0;
        scope.offset = Point::new(3.0, 5.0);
    };
    for density in [1, 2] {
        for (kind, in_dp, in_scope) in [
            (
                "drop",
                place().drop_shadow_value(shape, shadow()),
                place().drop_shadow(shape, scope),
            ),
            (
                "inner",
                place().inner_shadow_value(shape, shadow()),
                place().inner_shadow(shape, scope),
            ),
        ] {
            assert!(
                page_pixels(density, move || Page(in_dp.clone()))
                    == page_pixels(density, move || Page(in_scope.clone())),
                "{kind} shadow at density {density}"
            );
        }
    }
}

// How much of each pixel of a page of `PAGE` dp the round rect of 60 by 40 dp
// at (50, 40) covers, `density` pixels a dp, by 4 by 4 points.
fn box_mask(density: u8) -> Vec<f64> {
    let scale = f64::from(density);
    let (width, height) = (PAGE.0 * u32::from(density), PAGE.1 * u32::from(density));
    let held = |x: f64, y: f64| {
        let past = |at: f64, start: f64, length: f64| {
            ((at - start - length / 2.0).abs() - (length / 2.0 - 8.0)).max(0.0)
        };
        past(x, 50.0, 60.0).hypot(past(y, 40.0, 40.0)) <= 8.0
    };
    let points = [0.125, 0.375, 0.625, 0.875];
    let mut mask = Vec::new();
    for y in 0..height {
        for x in 0..width {
            let hits = points
                .iter()
                .flat_map(|dy| points.iter().map(move |dx| (dx, dy)))
                .filter(|&(dx, dy)| held((f64::from(x) + dx) / scale, (f64::from(y) + dy) / scale))
                .count();
            mask.push(hits as f64 / 16.0);
        }
    }
    mask
}

// `mask` under a Gaussian blur of `radius` pixels, two standard deviations,
// along both axes.
fn gaussian_blur(mask: &[f64], width: usize, radius: usize) -> Vec<f64> {
    let kernel: Vec<f64> = (0..=2 * radius)
        .map(|tap| (-2.0 * ((tap as f64 - radius as f64) / radius as f64).powi(2)).exp())
        .collect();
    let whole: f64 = kernel.iter().sum();
    let along = |source: &[f64], step: usize, line: usize| -> Vec<f64> {
        (0..source.len())
            .map(|at| {
                let place = at / step % line;
                let start = at - place * step;
                let taps = kernel.iter().enumerate().filter_map(|(tap, weight)| {
                    let from = (place + tap)
                        .checked_sub(radius)
                        .filter(|&from| from < line)?;
                    Some(source[start + from * step] * weight)
                });
                taps.sum::<f64>() / whole
            })
            .collect()
    };
    let height = mask.len() / width;
    along(&along(mask, 1, width), width, height)
}

#[test]
fn a_shadow_is_the_gaussian_blur_of_its_box_and_cuts_only_itself() {
    for density in [1, 2] {
        let mask = box_mask(density);
        let width = PAGE.0 * u32::from(density);
        let blurred = gaussian_blur(&mask, width as usize, 14 * usize::from(density));
        for (kind, coverage) in [
            (
                ShadowKind::Solid,
                (|blurred, _| blurred) as fn(f64, f64) -> f64,
            ),
            (ShadowKind::Gradient, |blurred, _| blurred),
            (ShadowKind::CutOut, |blurred, held| blurred * (1.0 - held)),
            (ShadowKind::Inner, |blurred, held| held * (1.0 - blurred)),
        ] {
            let page = page_pixels(density, move || OneShadow(kind));
            let mut worst = (0.0_f64, 0, 0);
            for (at, (&blurred, &held)) in (0u32..).zip(blurred.iter().zip(&mask)) {
                let (x, y) = (at % width, at / width);
                let expected = 255.0 * (1.0 - 0.8 * coverage(blurred, held));
                let drawn = f64::from(pixel_at(&page, width, x, y)[0]);
                let off = (drawn - expected).abs();
                if off > worst.0 {
                    worst = (off, x, y);
                }
            }
            // The corners of a drawn shadow are this far from the blur's.
            assert!(worst.0 <= 24.0, "{kind:?} at density {density}: {worst:?}");
        }
    }
}
