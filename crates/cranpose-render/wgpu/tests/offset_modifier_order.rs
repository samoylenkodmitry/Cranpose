//! `clip_to_bounds`, `rounded_corners`, `draw_behind`, and `border` before
//! `offset_with` stay at the outer unmoved coordinates on GPU.

use std::{cell::Cell, rc::Rc};

use cranpose_app_shell::AppShell;
use cranpose_core::{MutableState, location_key, rememberMutableStateOf};
use cranpose_render_wgpu::CapturedFrame;
use cranpose_ui::{Box, BoxSpec, Brush, Color, Modifier, Point, Rect, RoundedCornerShape};

use crate::support;

const SIZE: (u32, u32) = (120, 100);
const RED: Color = Color::from_rgb_u8(220, 40, 40);
const GREEN: Color = Color::from_rgb_u8(40, 180, 60);
const BLUE: Color = Color::from_rgb_u8(30, 80, 230);

fn rgb(frame: &CapturedFrame, x: u32, y: u32) -> (u8, u8, u8) {
    let i = ((y * frame.width + x) * 4) as usize;
    (frame.pixels[i], frame.pixels[i + 1], frame.pixels[i + 2])
}

fn assert_rgb(frame: &CapturedFrame, at: (u32, u32), expected: (u8, u8, u8), msg: &str) {
    let got = rgb(frame, at.0, at.1);
    assert!(
        got.0.abs_diff(expected.0) <= 6
            && got.1.abs_diff(expected.1) <= 6
            && got.2.abs_diff(expected.2) <= 6,
        "{msg}: at {at:?} expected {expected:?}, got {got:?}"
    );
}

fn render_gpu_after_shift<T: Copy + PartialEq + 'static>(
    initial: T,
    updated: T,
    modifier: impl Fn(MutableState<T>) -> Modifier + 'static,
) -> Option<CapturedFrame> {
    let (_lock, renderer) = support::headless_renderer_parts().ok()?;
    let handle: Rc<Cell<Option<MutableState<T>>>> = Rc::default();
    let capture = Rc::clone(&handle);
    let modifier = Rc::new(modifier);
    let mut shell = AppShell::new(
        renderer,
        location_key(file!(), line!(), column!()),
        move || {
            let state = rememberMutableStateOf(|| initial);
            capture.set(Some(state));
            let make = Rc::clone(&modifier);
            Box(
                Modifier::empty().fill_max_size().background(Color::WHITE),
                BoxSpec::default(),
                move || {
                    let outer = Modifier::empty()
                        .offset(20.0, 20.0)
                        .size_points(40.0, 40.0)
                        .then(make(state));
                    Box(outer, BoxSpec::default(), || {
                        Box(
                            Modifier::empty().fill_max_size().background(GREEN),
                            BoxSpec::default(),
                            || {},
                        );
                    });
                },
            );
        },
    );
    shell.set_viewport(SIZE.0 as f32, SIZE.1 as f32);
    shell.set_buffer_size(SIZE.0, SIZE.1);
    drop(support::settle(|| {
        support::update_and_capture(&mut shell, SIZE.0, SIZE.1)
    }));
    handle.get().expect("state").set(updated);
    Some(support::settle(|| {
        support::update_and_capture(&mut shell, SIZE.0, SIZE.1)
    }))
}

#[test]
fn clip_draw_behind_and_border_before_offset_with_stay_unmoved_on_gpu() {
    let Some(frame) = render_gpu_after_shift(0.0f32, 20.0f32, |travel| {
        Modifier::empty()
            .clip_to_bounds()
            .draw_behind(move |scope| {
                let rect = Rect {
                    x: 0.0,
                    y: 0.0,
                    width: scope.size().width,
                    height: travel.get(),
                };
                scope.draw_rect_at(rect, Brush::solid(RED));
            })
            .border(4.0, BLUE, RoundedCornerShape::uniform(0.0))
            .offset_with(move || Point::new(0.0, travel.get()))
    }) else {
        return;
    };
    assert_rgb(
        &frame,
        (35, 30),
        (220, 40, 40),
        "outer draw_behind in top gap",
    );
    assert_rgb(&frame, (35, 50), (40, 180, 60), "offset child inside clip");
    assert_rgb(
        &frame,
        (35, 58),
        (30, 80, 230),
        "outer border over offset child",
    );
    assert_rgb(
        &frame,
        (35, 70),
        (255, 255, 255),
        "offset child clipped past y=60",
    );
}

#[test]
fn rounded_clip_before_offset_with_keeps_rounded_clip_at_outer_bounds_on_gpu() {
    let Some(frame) = render_gpu_after_shift(Point::default(), Point::new(10.0, 0.0), |shift| {
        Modifier::empty()
            .rounded_corners(12.0)
            .clip_to_bounds()
            .offset_with(move || shift.get())
    }) else {
        return;
    };
    assert_rgb(&frame, (25, 40), (255, 255, 255), "unmoved left gap empty");
    assert_rgb(
        &frame,
        (45, 40),
        (40, 180, 60),
        "shifted child inside rounded clip",
    );
    assert_rgb(
        &frame,
        (59, 21),
        (255, 255, 255),
        "outer rounded corner clips child",
    );
    assert_rgb(
        &frame,
        (65, 40),
        (255, 255, 255),
        "shifted child clipped past x=60",
    );
}
