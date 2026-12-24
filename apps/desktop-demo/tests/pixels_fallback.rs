// Integration test verifying `desktop-app` boots windowlessly via
// `EmbeddedDemoApp`, renders fallback frames across core, glass, shader, 3D,
// and optional placeholder tabs on `PixelsRenderer` without panicking, and
// accepts custom platform HTTP and audio output backends at startup.

use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

use cranpose_app_shell::AppShell;
use cranpose_audio::backend::{
    clear_platform_output, is_compiled, open, set_platform_output, AudioOutputBackend, AudioSink,
    Renderer,
};
use cranpose_core::location_key;
use cranpose_render_pixels::PixelsRenderer;
use cranpose_services::{
    clear_platform_http_client, default_http_client, set_platform_http_client, AudioError,
    StubHttpClient,
};
use desktop_app::{app::DemoTab, EmbeddedDemoApp, DEMO_FONTS};

const WIDTH: u32 = 320;
const HEIGHT: u32 = 240;

#[test]
fn demo_tabs_render_cpu_fallback_without_panicking() {
    assert!(!DEMO_FONTS.is_empty());
    assert_eq!(
        cranpose_render_common::Renderer::capabilities(&PixelsRenderer::new()),
        cranpose::RendererCapabilities::SOFTWARE,
    );

    let tabs = [
        DemoTab::Counter,
        DemoTab::Layout,
        DemoTab::WebView,
        DemoTab::VideoPlayground,
        DemoTab::Music,
        DemoTab::Droste,
        DemoTab::Liquid,
        DemoTab::GlassTiles,
        DemoTab::GlassFeed,
        DemoTab::Shaders,
        DemoTab::Controls,
        DemoTab::Explainer,
        DemoTab::Room,
        DemoTab::Backrooms,
        DemoTab::Xr,
    ];

    let mut frame = vec![0u8; (WIDTH * HEIGHT * 4) as usize];
    for tab in tabs {
        frame.fill(0);
        let mut shell = AppShell::new_with_size(
            PixelsRenderer::new(),
            location_key(file!(), line!(), column!()),
            move || EmbeddedDemoApp(Some(tab)),
            (WIDTH, HEIGHT),
            (WIDTH as f32, HEIGHT as f32),
        );
        shell.update();
        shell
            .primary()
            .with_renderer(|renderer| renderer.draw(&mut frame, WIDTH, HEIGHT));
        assert!(
            frame.iter().any(|&byte| byte != 0),
            "tab {tab:?} produced an all-zero fallback frame",
        );
    }
}

struct RecordingAudioSink;
impl AudioSink for RecordingAudioSink {}

struct RecordingAudioBackend(Arc<AtomicBool>);
impl AudioOutputBackend for RecordingAudioBackend {
    fn open(&self, _renderer: Box<dyn Renderer>) -> Result<Box<dyn AudioSink>, AudioError> {
        self.0.store(true, Ordering::Relaxed);
        Ok(Box::new(RecordingAudioSink))
    }
}

struct SilentRenderer;
impl Renderer for SilentRenderer {
    fn set_device_format(&mut self, _sample_rate: f32, _channels: usize) {}
    fn render(&mut self, out: &mut [f32]) -> cranpose_audio::RenderStatus {
        out.fill(0.0);
        cranpose_audio::RenderStatus::Idle
    }
}

#[test]
fn custom_http_and_audio_backends_register_at_startup() {
    let stub = Arc::new(StubHttpClient::with_body("custom-http-ok"));
    set_platform_http_client(stub);
    let client = default_http_client();
    let body = pollster::block_on(client.get_text("https://example.invalid/ping"))
        .expect("custom HTTP client serves response");
    clear_platform_http_client();
    assert_eq!(body, "custom-http-ok");

    let opened = Arc::new(AtomicBool::new(false));
    set_platform_output(Arc::new(RecordingAudioBackend(Arc::clone(&opened))));
    assert!(is_compiled());
    let sink = open(Box::new(SilentRenderer)).expect("custom audio backend opens");
    drop(sink);
    clear_platform_output();
    assert!(opened.load(Ordering::Relaxed));
}
