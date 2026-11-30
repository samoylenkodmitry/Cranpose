use std::{cell::RefCell, rc::Rc};

use cranpose_app_shell::AppShell;
use cranpose_core::{MutableState, location_key, rememberMutableStateOf};
use cranpose_macros::composable;
use cranpose_render_pixels::{Picture, PixelRect, PixelsRenderer};
use cranpose_ui::{Box, BoxSpec, Modifier, Text, TextStyle};
use cranpose_ui_graphics::Color;

type Step = Rc<RefCell<Option<MutableState<u32>>>>;

#[composable]
fn MovingScene(captured: Step) {
    let step = rememberMutableStateOf(|| 0u32);
    *captured.borrow_mut() = Some(step);
    let n = step.value();
    Box(
        Modifier::empty().fill_max_size(),
        BoxSpec::default(),
        move || {
            Box(
                Modifier::empty()
                    .offset(12.0 + (n * 19) as f32, 10.0 + (n * 7) as f32)
                    .width(42.0)
                    .height(24.0)
                    .background(Color::from_rgb_u8(
                        u8::try_from(40_u32.wrapping_add(n.wrapping_mul(50)) & 0xff)
                            .expect("masked to u8"),
                        u8::try_from(200_u32.wrapping_sub(n.wrapping_mul(30)) & 0xff)
                            .expect("masked to u8"),
                        180,
                    )),
                BoxSpec::default(),
                || {},
            );
            Text(
                format!("Step {n}"),
                Modifier::empty().offset(14.0, 56.0),
                TextStyle::default(),
            );
        },
    );
}

#[test]
fn draw_picture_area_in_frame_matches_full_redraw_and_respects_bounds() {
    let width = 180u32;
    let height = 110u32;
    let scale = 1.5f32;
    let bytes = (width * height * 4) as usize;
    let captured: Step = Rc::new(RefCell::new(None));
    let captured_in_ui = Rc::clone(&captured);

    let mut shell = AppShell::new_with_size_and_density(
        PixelsRenderer::new(),
        location_key(file!(), line!(), column!()),
        move || MovingScene(Rc::clone(&captured_in_ui)),
        (width, height),
        (width as f32 / scale, height as f32 / scale),
        scale,
    );

    let mut picture = Picture::default();
    let mut areas = Vec::new();
    let mut kept = vec![0u8; bytes];
    let mut full = vec![0u8; bytes];

    for step in 0..6u32 {
        if step > 0 {
            captured.borrow().expect("state").set(step);
        }
        shell.update();
        shell.primary().with_renderer(|renderer| {
            renderer.update_picture(&mut picture, width, height, scale, &mut areas);
            for &area in &areas {
                renderer.draw_picture_area_in_frame(&picture, area, &mut kept, width);
            }
            renderer.draw_scaled(&mut full, width, height, scale);
        });
        assert_eq!(
            kept, full,
            "step {step}: strided in-frame update must match full draw byte-for-byte; areas={areas:?}"
        );
    }

    // Invalid bounds and undersized buffers must be safe no-ops leaving pixels intact.
    let expected = kept.clone();
    shell.primary().with_renderer(|renderer| {
        renderer.draw_picture_area_in_frame(
            &picture,
            PixelRect {
                x: width - 4,
                y: 0,
                width: 8,
                height: 8,
            },
            &mut kept,
            width,
        );
        renderer.draw_picture_area_in_frame(
            &picture,
            PixelRect {
                x: 0,
                y: height - 2,
                width: 10,
                height: 6,
            },
            &mut kept,
            width,
        );
        renderer.draw_picture_area_in_frame(
            &picture,
            PixelRect {
                x: 0,
                y: 0,
                width: 0,
                height: 10,
            },
            &mut kept,
            width,
        );
        let mut short = vec![0xA5u8; 16];
        renderer.draw_picture_area_in_frame(
            &picture,
            PixelRect {
                x: 0,
                y: 0,
                width: 8,
                height: 8,
            },
            &mut short,
            8,
        );
        assert!(short.iter().all(|&b| b == 0xA5));
    });
    assert_eq!(kept, expected);
}
