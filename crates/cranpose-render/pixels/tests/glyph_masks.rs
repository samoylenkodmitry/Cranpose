//! A renderer keeps the masks of the glyphs it drew: a text that changes
//! draws the same pixels as a renderer that never drew text before.

use std::{cell::RefCell, rc::Rc};

use cranpose_app_shell::AppShell;
use cranpose_core::{MutableState, location_key, rememberMutableStateOf};
use cranpose_macros::composable;
use cranpose_render_pixels::PixelsRenderer;
use cranpose_ui::{Column, ColumnSpec, Modifier, SpanStyle, Text, TextStyle, text::TextUnit};

const WIDTH: u32 = 200;
const HEIGHT: u32 = 90;

type Count = Rc<RefCell<Option<MutableState<u32>>>>;

fn style(size: f32) -> TextStyle {
    TextStyle {
        span_style: SpanStyle {
            font_size: TextUnit::Sp(size),
            ..SpanStyle::default()
        },
        ..TextStyle::default()
    }
}

#[composable]
fn Counter(start: u32, captured: Count) {
    let count = rememberMutableStateOf(move || start);
    *captured.borrow_mut() = Some(count);
    let n = count.value();
    Column(Modifier::empty(), ColumnSpec::default(), move || {
        Text(format!("Running for {n} s"), Modifier::empty(), style(14.0));
        Text(format!("{n} of 90"), Modifier::empty(), style(22.0));
    });
}

fn shell(start: u32) -> (AppShell<PixelsRenderer>, Count) {
    let captured: Count = Rc::default();
    let content = Rc::clone(&captured);
    let shell = AppShell::new_with_size(
        PixelsRenderer::new(),
        location_key(file!(), line!(), column!()),
        move || Counter(start, Rc::clone(&content)),
        (WIDTH, HEIGHT),
        (WIDTH as f32, HEIGHT as f32),
    );
    (shell, captured)
}

fn frame(shell: &mut AppShell<PixelsRenderer>) -> Vec<u8> {
    shell.update();
    let mut pixels = vec![0u8; (WIDTH * HEIGHT * 4) as usize];
    shell
        .primary()
        .with_renderer(|renderer| renderer.draw(&mut pixels, WIDTH, HEIGHT));
    pixels
}

#[test]
fn changed_text_draws_as_a_fresh_renderer_draws_it() {
    let (mut kept, captured) = shell(0);
    frame(&mut kept);
    for n in [1, 10, 19, 88, 9] {
        let count = (*captured.borrow()).expect("the composition remembered the count");
        count.set(n);
        let drawn = frame(&mut kept);
        let pixels = drawn.as_chunks::<4>().0;
        assert!(
            pixels.iter().any(|pixel| *pixel != pixels[0]),
            "{n}: the frame shows no text"
        );
        let (mut fresh, _) = shell(n);
        assert!(
            drawn == frame(&mut fresh),
            "{n}: the renderer that drew earlier texts drew different pixels"
        );
    }
}

#[test]
fn static_text_at_integer_origin_draws_same_bytes_as_origin_zero() {
    // At 13 sp, 10 'B' glyphs place 'H' at local x = 84.49999237, which crosses
    // a half-pixel boundary when added to integer origin 64 before rounding.
    const SAMPLE: &str = "BBBBBBBBBBH";
    const CROP_W: usize = 120;
    const CROP_H: usize = 32;
    const OFFSET_X: usize = 64;

    let render_at = |ox: f32| {
        let mut app = AppShell::new_with_size(
            PixelsRenderer::new(),
            location_key(file!(), line!(), column!()),
            move || {
                Text(SAMPLE, Modifier::empty().offset(ox, 0.0), style(13.0));
            },
            (WIDTH, HEIGHT),
            (WIDTH as f32, HEIGHT as f32),
        );
        frame(&mut app)
    };
    let crop = |pixels: &[u8], start_x: usize| {
        let mut out = Vec::with_capacity(CROP_W * CROP_H * 4);
        for row in 0..CROP_H {
            let from = (row * WIDTH as usize + start_x) * 4;
            out.extend_from_slice(&pixels[from..from + CROP_W * 4]);
        }
        out
    };

    let at_zero = crop(&render_at(0.0), 0);
    let at_offset = crop(&render_at(OFFSET_X as f32), OFFSET_X);
    assert!(
        at_zero.iter().any(|&b| b != 0),
        "boundary text must draw visible pixels"
    );
    assert_eq!(
        at_offset, at_zero,
        "PixelsRenderer static text at integer origin {OFFSET_X} must match origin 0 byte for byte"
    );
}
