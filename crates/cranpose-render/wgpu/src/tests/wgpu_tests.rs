use cranpose_render_common::{Renderer, scene_store::ItemRef};
use cranpose_ui_graphics::{GraphicsLayer, Size};

use super::*;

static TEST_FONT: &[u8] = cranpose_render_common::text_fonts::DEFAULT_FONT_BYTES;

#[path = "inspector_overlay.rs"]
mod inspector_overlay;

#[test]
fn dev_overlay_is_recorded_outside_app_graph() {
    let mut renderer = WgpuRenderer::new(&[]);
    let overlay = test_support::prepared_text("240 FPS | avg 4.0ms | p95 4.5ms");
    renderer.draw_dev_overlay(
        &overlay,
        Size {
            width: 800.0,
            height: 600.0,
        },
    );

    assert!(
        renderer.frontend.scene.root_layer().is_none(),
        "dev overlay must not be mixed into the app scene graph"
    );

    let root = renderer
        .frontend
        .dev_overlay
        .root_layer()
        .expect("overlay graph");
    let Some(ItemRef::Layer(overlay)) = root.items().next_back() else {
        panic!("dev overlay should be the final top-level layer");
    };

    assert_eq!(overlay.node_id(), None);
    assert_eq!(
        overlay.graphics_layer().compositing_strategy,
        GraphicsLayer::default().compositing_strategy,
        "dev overlay should not allocate an offscreen surface"
    );
}

#[test]
fn renderer_measurement_uses_software_text_service_without_render_cache_side_effect() {
    let mut renderer = WgpuRenderer::new(&[TEST_FONT]);
    let app_context = cranpose_ui::AppContext::new();
    renderer.attach_app_context_services(&app_context);

    let metrics = app_context.enter(|| {
        let text = cranpose_ui::text::AnnotatedString::from("phase local text cache");
        let style = cranpose_ui::text::TextStyle {
            span_style: cranpose_ui::text::SpanStyle {
                font_size: cranpose_ui::text::TextUnit::Sp(14.0),
                ..Default::default()
            },
            paragraph_style: cranpose_ui::text::ParagraphStyle {
                platform_style: Some(cranpose_ui::text::PlatformParagraphStyle {
                    include_font_padding: None,
                    shaping: Some(cranpose_ui::text::TextShaping::Basic),
                }),
                ..Default::default()
            },
        };
        cranpose_ui::text::measure_text(&text, &style)
    });

    assert!(
        metrics.width > 0.0,
        "software text service should measure text"
    );
}

#[test]
fn renderer_attached_text_service_measures_long_multiline_text_with_software_line_height() {
    let mut renderer = WgpuRenderer::new(&[TEST_FONT]);
    let app_context = cranpose_ui::AppContext::new();
    renderer.attach_app_context_services(&app_context);

    let prepared = app_context.enter(|| {
        let text = cranpose_ui::text::AnnotatedString::from(
            (0..48)
                .map(|line| format!("// markdown code line {line:02}"))
                .collect::<Vec<_>>()
                .join("\n"),
        );
        let style = cranpose_ui::text::TextStyle::default();
        cranpose_ui::text::prepare_text_layout(
            &text,
            &style,
            cranpose_ui::text::TextLayoutOptions::default(),
            Some(952.0),
        )
    });

    assert_eq!(prepared.metrics().line_count, 48);
    assert!(
        prepared.metrics().line_height > 18.0,
        "renderer-attached text service must not use fallback monospaced line height: {:?}",
        prepared.metrics()
    );
    assert!(
        prepared.metrics().height > 900.0,
        "48 software-measured lines should not collapse to a viewport-sized block: {:?}",
        prepared.metrics()
    );
}

#[cfg(not(target_arch = "wasm32"))]
fn viewport_limit_shell(
    adapter: &wgpu::Adapter,
    viewport_dims: Option<[u32; 2]>,
) -> (
    cranpose_app_shell::AppShell<WgpuRenderer>,
    cranpose_core::MutableState<u32>,
    cranpose_core::MutableState<u32>,
) {
    use std::{cell::RefCell, rc::Rc};

    use cranpose_ui::{
        Box, BoxSpec, Color, CompositingStrategy, Modifier, Text, TextStyle,
        text::{SpanStyle, TextUnit},
    };

    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("viewport-limit-test"),
        required_features: optional_device_features(adapter),
        required_limits: adapter.limits(),
        experimental_features: wgpu::ExperimentalFeatures::disabled(),
        memory_hints: wgpu::MemoryHints::default(),
        trace: wgpu::Trace::Off,
    }))
    .expect("device");
    let mut renderer = WgpuRenderer::new(&[TEST_FONT]);
    renderer.init_gpu_compiling_inline_for_tests(GpuTarget::on_adapter(
        adapter,
        Arc::new(device),
        Arc::new(queue),
        wgpu::TextureFormat::Rgba8Unorm,
    ));
    if let (Some(dims), PresentBackend::Sync(sync)) = (viewport_dims, &mut renderer.backend) {
        let max_tex = sync.renderer.device.limits().max_texture_dimension_2d;
        sync.renderer
            .surface_atlases
            .apply_viewport_dims_limit(max_tex, dims);
    }
    let states = Rc::new(RefCell::new(None));
    let capture = Rc::clone(&states);
    let mut shell = cranpose_app_shell::AppShell::new_with_size_and_density(
        renderer,
        cranpose_core::location_key(file!(), line!(), column!()),
        move || {
            let count = cranpose_core::rememberMutableStateOf(|| 2u32);
            let frame = cranpose_core::rememberMutableStateOf(|| 0u32);
            *capture.borrow_mut() = Some((count, frame));
            Box(
                Modifier::empty()
                    .size_points(650.0, 350.0)
                    .background(Color(0.95, 0.96, 0.98, 1.0)),
                BoxSpec::default(),
                move || {
                    let (n, f) = (count.get(), frame.get());
                    for index in 0..n {
                        Box(
                            Modifier::empty()
                                .size_points(644.0, 340.0)
                                .graphics_layer_value(GraphicsLayer {
                                    compositing_strategy: CompositingStrategy::Offscreen,
                                    ..Default::default()
                                })
                                .background(Color(0.2 + index as f32 * 0.1, 0.4, 0.7, 1.0))
                                .rounded_corners(6.0),
                            BoxSpec::default(),
                            move || {
                                Text(
                                    format!("vp-{index}-{f}"),
                                    Modifier::empty().offset(12.0, 12.0),
                                    TextStyle::from_span_style(SpanStyle {
                                        color: Some(Color(1.0, 1.0, 1.0, 1.0)),
                                        font_size: TextUnit::Sp(14.0),
                                        ..Default::default()
                                    }),
                                );
                            },
                        );
                    }
                },
            );
        },
        (1300, 700),
        (650.0, 350.0),
        2.0,
    );
    shell.update();
    let (count, frame) = states.borrow().as_ref().copied().expect("states");
    (shell, count, frame)
}

#[cfg(not(target_arch = "wasm32"))]
fn render_viewport_step(
    shell: &mut cranpose_app_shell::AppShell<WgpuRenderer>,
    (count, frame): (
        cranpose_core::MutableState<u32>,
        cranpose_core::MutableState<u32>,
    ),
    cards: u32,
    tick: u32,
) -> (RenderStatsSnapshot, Vec<u8>) {
    shell.debug_enter_app_context(|| {
        count.set(cards);
        frame.set(tick);
    });
    shell.update();
    shell.primary().with_renderer(|r| {
        let pixels = r.capture_frame(1300, 700).expect("capture").pixels;
        (r.last_frame_stats().expect("stats"), pixels)
    })
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn atlas_limit_respects_viewport_dims_below_texture_limit() {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let Ok(adapter) = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::LowPower,
        ..Default::default()
    })) else {
        eprintln!("skipping (no headless WGPU adapter)");
        return;
    };
    let (mut reference, rc, rf) = viewport_limit_shell(&adapter, None);
    let (mut limited_h, hc, hf) = viewport_limit_shell(&adapter, Some([4096, 2048]));
    let (mut limited_w, wc, wf) = viewport_limit_shell(&adapter, Some([2048, 4096]));

    // Four 1288x680 cards need 2720 px of height: one atlas under 4096, two
    // atlases whenever either GL MAX_VIEWPORT_DIMS axis is 2048.
    let _ = render_viewport_step(&mut reference, (rc, rf), 4, 0);
    let _ = render_viewport_step(&mut limited_h, (hc, hf), 4, 0);
    let _ = render_viewport_step(&mut limited_w, (wc, wf), 4, 0);
    let (ref_four, ref_four_px) = render_viewport_step(&mut reference, (rc, rf), 4, 1);
    let (h_four, h_four_px) = render_viewport_step(&mut limited_h, (hc, hf), 4, 1);
    let (w_four, w_four_px) = render_viewport_step(&mut limited_w, (wc, wf), 4, 1);
    assert_eq!(ref_four.isolated_layer_renders, 4);
    assert_eq!(h_four.pass_count, ref_four.pass_count + 1);
    assert_eq!(w_four.pass_count, ref_four.pass_count + 1);
    assert_eq!(h_four_px, ref_four_px);
    assert_eq!(w_four_px, ref_four_px);

    // Two cards (1360 px) fit in one atlas under both 2048 and 4096 and must
    // keep identical draw counts and byte-equal pixels.
    let (ref_two, ref_two_px) = render_viewport_step(&mut reference, (rc, rf), 2, 2);
    let (h_two, h_two_px) = render_viewport_step(&mut limited_h, (hc, hf), 2, 2);
    let (w_two, w_two_px) = render_viewport_step(&mut limited_w, (wc, wf), 2, 2);
    assert_eq!(h_two.pass_count, ref_two.pass_count);
    assert_eq!(w_two.pass_count, ref_two.pass_count);
    assert_eq!(h_two.draw_calls, ref_two.draw_calls);
    assert_eq!(w_two.draw_calls, ref_two.draw_calls);
    assert_eq!(h_two_px, ref_two_px);
    assert_eq!(w_two_px, ref_two_px);
}
