#![cfg(feature = "font-hinting")]
// `WgpuRenderer::set_font_hinting`: the glyphs that the atlas holds.

use cranpose_app_shell::AppShell;
use cranpose_core::location_key;
use cranpose_render_wgpu::WgpuRenderer;
use cranpose_text::FontHinting;
use cranpose_ui::{
    Color, Modifier, Text, TextStyle,
    text::{SpanStyle, TextUnit},
};

use crate::support::{
    self,
    device::{HeadlessDevice, Pipelines},
};

const SIZE: (u32, u32) = (40, 40);

// The brightest pixel of each row that a letter of one stem lights, from the
// top.
fn lit_rows(hinting: FontHinting) -> Vec<u8> {
    let _lock = support::lock_gpu_test();
    let device = HeadlessDevice::request(
        wgpu::Backends::all(),
        wgpu::Limits::default(),
        "font hinting",
    )
    .expect("a device");
    let mut renderer = WgpuRenderer::default();
    renderer.set_font_hinting(hinting);
    device.attach(
        &mut renderer,
        wgpu::TextureFormat::Rgba8Unorm,
        Pipelines::Inline,
    );
    let mut shell = AppShell::new_with_size_and_density(
        renderer,
        location_key(file!(), line!(), column!()),
        || {
            let style = TextStyle::from_span_style(SpanStyle {
                color: Some(Color::WHITE),
                font_size: TextUnit::Sp(13.0),
                ..SpanStyle::default()
            });
            let page = Modifier::empty().fill_max_size().background(Color::BLACK);
            Text("l", page, style);
        },
        SIZE,
        (SIZE.0 as f32, SIZE.1 as f32),
        1.0,
    );
    shell.update();
    let frame = shell
        .renderer()
        .capture_frame(SIZE.0, SIZE.1)
        .expect("a frame");
    let (pixels, _) = frame.pixels.as_chunks::<4>();
    pixels
        .chunks_exact(usize::try_from(SIZE.0).expect("a width"))
        .filter_map(|row| row.iter().map(|pixel| pixel[0]).max())
        .filter(|&light| light > 0)
        .collect()
}

#[test]
fn a_renderer_with_slight_hinting_lights_whole_rows() {
    let hinted = lit_rows(FontHinting::Slight);
    assert!(
        !hinted.is_empty() && hinted.iter().all(|&light| light == hinted[0]),
        "{hinted:?}"
    );
    let plain = lit_rows(FontHinting::None);
    assert!(plain.iter().any(|&light| light != plain[0]), "{plain:?}");
}
