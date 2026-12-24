//! Texts that draw from images in place of the glyph atlas, in a list that
//! scrolls.

use std::{cell::Cell, rc::Rc};

use cranpose_app_shell::AppShell;
use cranpose_core::location_key;
use cranpose_foundation::lazy::{LazyItems, LazyListScope, LazyListState, rememberLazyListState};
use cranpose_render_wgpu::WgpuRenderer;
use cranpose_ui::{
    Color, Modifier, ParagraphStyle, Text, TextStyle, composable,
    text::{SpanStyle, TextMotion, TextUnit},
    widgets::{LazyColumn, LazyColumnSpec},
};

use crate::support::{
    self,
    device::{HeadlessDevice, Pipelines},
};

// Its letters from A to G have colors of their own.
const PAINTS: &[u8] = include_bytes!("../../common/tests/fonts/CranposeTestPaints.ttf");
const WIDTH: u32 = 640;
const HEIGHT: u32 = 240;
const ROWS: usize = 2000;

// A list whose rows hold a text each, no two alike.
#[composable]
fn List(style: TextStyle, state: LazyListState) {
    LazyColumn(
        Modifier::empty()
            .size_points(WIDTH as f32, HEIGHT as f32)
            .background(Color::BLACK),
        state,
        LazyColumnSpec::new(),
        move |scope| {
            scope.items(
                LazyItems::new(ROWS).key(|row: usize| row as u64),
                move |row| {
                    Text(letters(row), Modifier::empty(), style.clone());
                },
            );
        },
    );
}

// `row` as eight digits from A to G.
fn letters(mut row: usize) -> String {
    let mut digit = || {
        let letter = ["A", "B", "C", "D", "E", "F", "G"][row % 7];
        row /= 7;
        letter
    };
    std::array::from_fn::<_, 8, _>(|_| digit()).concat()
}

fn style(size: f32, motion: TextMotion) -> TextStyle {
    TextStyle {
        span_style: SpanStyle {
            color: Some(Color::WHITE),
            font_size: TextUnit::Sp(size),
            ..Default::default()
        },
        paragraph_style: ParagraphStyle {
            text_motion: Some(motion),
            ..Default::default()
        },
    }
}

struct Scrolled {
    // The images that the frames drew.
    drawn: usize,
    // The rows that they showed.
    rows: usize,
    // The images that the last frame left in the cache.
    kept: usize,
}

// Draws the list in `style` over `frames` frames, each `step` pixels on.
fn scroll(style: TextStyle, (mut frames, step): (u16, f32)) -> Scrolled {
    let _lock = support::lock_gpu_test();
    let device = HeadlessDevice::request(
        wgpu::Backends::all(),
        wgpu::Limits::default(),
        "text images in a list",
    )
    .expect("a device");
    let mut renderer = WgpuRenderer::new(&[PAINTS]);
    device.attach(
        &mut renderer,
        wgpu::TextureFormat::Bgra8UnormSrgb,
        Pipelines::Inline,
    );
    let held: Rc<Cell<Option<LazyListState>>> = Rc::default();
    let state = Rc::clone(&held);
    let mut shell = AppShell::new_with_size_and_density(
        renderer,
        location_key(file!(), line!(), column!()),
        move || {
            let list = rememberLazyListState();
            state.set(Some(list));
            List(style.clone(), list);
        },
        (WIDTH, HEIGHT),
        (WIDTH as f32, HEIGHT as f32),
        1.0,
    );
    let list = held.get().expect("a composed list");
    let mut drawn = 0;
    loop {
        shell.update();
        let renderer = shell.renderer();
        renderer.capture_frame(WIDTH, HEIGHT).expect("a frame");
        let stats = renderer.last_frame_stats().expect("the frame's stats");
        drawn += usize::try_from(stats.text_image_cache_misses).expect("a count");
        frames -= 1;
        if frames == 0 {
            let info = shell.debug_enter_app_context(|| list.layout_info());
            let row = info.visible_items_info.last().expect("a row in view");
            return Scrolled {
                drawn,
                rows: row.index + 1,
                kept: usize::try_from(stats.text_pool_size).expect("a count"),
            };
        }
        shell.debug_enter_app_context(|| list.dispatch_scroll_delta(-step));
    }
}

#[cfg(feature = "color-glyphs")]
#[test]
fn a_color_text_draws_one_image_while_it_scrolls_over_an_edge() {
    let Scrolled { drawn, rows, .. } = scroll(style(16.0, TextMotion::Static), (60, 3.0));
    assert_eq!(drawn, rows);
}

#[test]
fn a_list_drops_the_images_of_texts_it_left_behind() {
    let scrolled = scroll(style(56.0, TextMotion::Animated), (240, 56.0));
    let Scrolled { drawn, rows, kept } = scrolled;
    assert!(
        drawn >= rows && kept < rows / 2,
        "{kept} images of {rows} rows"
    );
}
