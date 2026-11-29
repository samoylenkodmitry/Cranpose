use std::{cell::RefCell, rc::Rc, sync::Arc};

use cranpose_app_shell::AppShell;
use cranpose_core::{MutableState, location_key};
use cranpose_render_common::{
    Renderer,
    graph::{LayerNode, ProjectiveTransform},
};
use cranpose_render_wgpu::{
    GpuTarget, RenderStatsSnapshot, WgpuRenderer, optional_device_features,
};
use cranpose_ui::{
    AppContext, Box, BoxSpec, CompositingStrategy, Modifier, Text, TextStyle,
    text::{SpanStyle, TextUnit},
};
use cranpose_ui_graphics::{Color, GraphicsLayer, Rect};
use support::solid_rect;

use crate::{shared_test_support, support};

fn downlevel_uniform_renderer() -> Result<(WgpuRenderer, Arc<wgpu::Device>), String> {
    let adapter = support::device::headless_adapter(wgpu::Backends::all())?;
    let required_limits = wgpu::Limits::downlevel_defaults().using_resolution(adapter.limits());
    assert_eq!(
        required_limits.max_uniform_buffer_binding_size, 16384,
        "test premise: downlevel uniform binding cap is 16 KiB"
    );
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("Downlevel Uniform Limit Test Device"),
        required_features: wgpu::Features::empty(),
        required_limits,
        experimental_features: wgpu::ExperimentalFeatures::disabled(),
        memory_hints: wgpu::MemoryHints::default(),
        trace: wgpu::Trace::Off,
    }))
    .map_err(|err| format!("device request failed: {err:?}"))?;

    let device = Arc::new(device);
    let mut renderer = WgpuRenderer::new(&[support::TEST_FONT]);
    // Compiled where first needed, the captured frame holds no stand-in draw.
    renderer.init_gpu_compiling_inline_for_tests(GpuTarget::on_adapter(
        &adapter,
        Arc::clone(&device),
        Arc::new(queue),
        wgpu::TextureFormat::Bgra8UnormSrgb,
    ));
    Ok((renderer, device))
}

fn many_shapes_graph(shape_count: usize, width: f32, height: f32) -> LayerNode {
    let columns = 32usize;
    let cell = width / columns as f32;
    let children = (0..shape_count)
        .map(|index| {
            let col = index % columns;
            let row = index / columns;
            solid_rect(
                Rect {
                    x: col as f32 * cell,
                    y: (row as f32 * 3.0) % height,
                    width: cell.max(1.0) - 0.5,
                    height: 2.5,
                },
                Color(
                    0.2 + (index % 5) as f32 * 0.15,
                    0.3,
                    0.9 - (index % 7) as f32 * 0.1,
                    1.0,
                ),
            )
        })
        .collect();
    shared_test_support::layer_node(
        Rect {
            x: 0.0,
            y: 0.0,
            width,
            height,
        },
        ProjectiveTransform::identity(),
        GraphicsLayer::default(),
        children,
    )
}

#[test]
fn renderer_survives_downlevel_uniform_binding_limit() {
    let _lock = support::gpu_test_lock();
    let (mut renderer, device) = match downlevel_uniform_renderer() {
        Ok(parts) => parts,
        Err(err) => {
            eprintln!("skipping downlevel uniform limit test, headless WGPU init failed: {err}");
            return;
        }
    };

    let error_scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let app_context = AppContext::new();
    renderer.attach_app_context_services(&app_context);
    renderer
        .scene_mut()
        .describe(&many_shapes_graph(300, 256.0, 256.0));
    let frame = app_context.enter(|| renderer.capture_frame(256, 256));
    let validation = pollster::block_on(error_scope.pop());

    assert!(
        validation.is_none(),
        "rendering on a 16 KiB uniform-binding device must not raise validation errors: {validation:?}"
    );
    let frame = frame.expect("capture should succeed on a downlevel-uniform device");
    let index = ((frame.width + 17) * 4) as usize;
    let pixel = &frame.pixels[index..index + 3];
    // Green is 0.3 (`76.5 / 255`), a half-integer tie that Metal rounds to 77
    // while Intel Gen12 Vulkan ROP rounds to 76.
    let matches = if support::renders_copy_free() {
        pixel == [128, 77, 178]
    } else {
        pixel[0] == 128 && (76..=77).contains(&pixel[1]) && pixel[2] == 178
    };
    assert!(
        matches,
        "an interior shape pixel must preserve the deterministic linear output bytes: {pixel:?}"
    );
}

fn effective_device_atlas_limit(device: &wgpu::Device) -> u32 {
    let bound = match device.max_viewport_dims() {
        Some([w, h]) => device.limits().max_texture_dimension_2d.min(w).min(h),
        None => device.limits().max_texture_dimension_2d,
    };
    if bound == 0 {
        return 1;
    }
    (1u32 << (u32::BITS - 1 - bound.leading_zeros())).min(4096)
}

fn viewport_limit_shell(
    adapter: &wgpu::Adapter,
    card_px: (u32, u32),
    window_px: (u32, u32),
    viewport_dims: Option<[u32; 2]>,
) -> (AppShell<WgpuRenderer>, MutableState<u32>, MutableState<u32>) {
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("viewport-limit-test"),
        required_features: optional_device_features(adapter),
        required_limits: adapter.limits(),
        experimental_features: wgpu::ExperimentalFeatures::disabled(),
        memory_hints: wgpu::MemoryHints::default(),
        trace: wgpu::Trace::Off,
    }))
    .expect("device");
    let target = GpuTarget::on_adapter(
        adapter,
        Arc::new(device),
        Arc::new(queue),
        wgpu::TextureFormat::Rgba8Unorm,
    );
    let mut renderer = WgpuRenderer::new(&[support::TEST_FONT]);
    if let Some(dims) = viewport_dims {
        renderer.set_max_viewport_dims(Some(dims));
    }
    renderer.init_gpu_compiling_inline_for_tests(target);
    let states = Rc::new(RefCell::new(None));
    let capture = Rc::clone(&states);
    let (card_w_dp, card_h_dp) = (card_px.0 as f32 / 2.0, card_px.1 as f32 / 2.0);
    let (win_w_dp, win_h_dp) = (window_px.0 as f32 / 2.0, window_px.1 as f32 / 2.0);
    let mut shell = AppShell::new_with_size_and_density(
        renderer,
        location_key(file!(), line!(), column!()),
        move || {
            let count = cranpose_core::rememberMutableStateOf(|| 2u32);
            let frame = cranpose_core::rememberMutableStateOf(|| 0u32);
            *capture.borrow_mut() = Some((count, frame));
            Box(
                Modifier::empty()
                    .size_points(win_w_dp, win_h_dp)
                    .background(Color(0.95, 0.96, 0.98, 1.0)),
                BoxSpec::default(),
                move || {
                    let (n, f) = (count.get(), frame.get());
                    for index in 0..n {
                        Box(
                            Modifier::empty()
                                .size_points(card_w_dp, card_h_dp)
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
        window_px,
        (win_w_dp, win_h_dp),
        2.0,
    );
    shell.update();
    let (count, frame) = states.borrow().as_ref().copied().expect("states");
    (shell, count, frame)
}

fn render_viewport_step(
    shell: &mut AppShell<WgpuRenderer>,
    (count, frame): (MutableState<u32>, MutableState<u32>),
    window_px: (u32, u32),
    cards: u32,
    tick: u32,
) -> (RenderStatsSnapshot, Vec<u8>) {
    shell.debug_enter_app_context(|| {
        count.set(cards);
        frame.set(tick);
    });
    shell.update();
    shell.primary().with_renderer(|r| {
        let pixels = r
            .capture_frame(window_px.0, window_px.1)
            .expect("capture")
            .pixels;
        (r.last_frame_stats().expect("stats"), pixels)
    })
}

#[test]
fn atlas_limit_respects_viewport_dims_below_texture_limit() {
    let _lock = support::gpu_test_lock();
    let Ok(adapter) = support::device::headless_adapter(wgpu::Backends::all()) else {
        eprintln!("skipping (no headless WGPU adapter)");
        return;
    };
    if let Ok(gl_adapter) = support::device::headless_adapter(wgpu::Backends::GL)
        && let Ok((gl_device, _gl_queue)) =
            pollster::block_on(gl_adapter.request_device(&wgpu::DeviceDescriptor {
                label: Some("gl-viewport-limit-check"),
                required_features: wgpu::Features::empty(),
                required_limits: gl_adapter.limits(),
                experimental_features: wgpu::ExperimentalFeatures::disabled(),
                memory_hints: wgpu::MemoryHints::default(),
                trace: wgpu::Trace::Off,
            }))
    {
        let dims = gl_device.max_viewport_dims();
        assert!(
            dims.is_some_and(|[w, h]| w > 0 && h > 0),
            "GL device must report positive MAX_VIEWPORT_DIMS: {dims:?}"
        );
    }

    let (probe_device, _probe_queue) =
        pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("viewport-limit-probe"),
            required_features: optional_device_features(&adapter),
            required_limits: adapter.limits(),
            experimental_features: wgpu::ExperimentalFeatures::disabled(),
            memory_hints: wgpu::MemoryHints::default(),
            trace: wgpu::Trace::Off,
        }))
        .expect("probe device");
    let ref_limit = effective_device_atlas_limit(&probe_device);
    drop(probe_device);
    assert!(
        ref_limit >= 1024,
        "test premise: effective device atlas limit must be at least 1024, got {ref_limit}"
    );
    let small_limit = ref_limit / 2;
    let card_px = (small_limit * 5 / 8, small_limit * 3 / 8);
    let window_px = (card_px.0 + 16, card_px.1 + 16);

    let (mut reference, rc, rf) = viewport_limit_shell(&adapter, card_px, window_px, None);
    let (mut limited_h, hc, hf) =
        viewport_limit_shell(&adapter, card_px, window_px, Some([ref_limit, small_limit]));
    let (mut limited_w, wc, wf) =
        viewport_limit_shell(&adapter, card_px, window_px, Some([small_limit, ref_limit]));

    // Four cards of (5/8 * small, 3/8 * small) px fit in one atlas at ref_limit
    // (height 1.5 * small <= 2 * small = ref_limit) and split across two atlases
    // whenever either viewport axis is capped to small_limit.
    render_viewport_step(&mut reference, (rc, rf), window_px, 4, 0);
    render_viewport_step(&mut limited_h, (hc, hf), window_px, 4, 0);
    render_viewport_step(&mut limited_w, (wc, wf), window_px, 4, 0);
    let (ref_four, ref_four_px) = render_viewport_step(&mut reference, (rc, rf), window_px, 4, 1);
    let (h_four, h_four_px) = render_viewport_step(&mut limited_h, (hc, hf), window_px, 4, 1);
    let (w_four, w_four_px) = render_viewport_step(&mut limited_w, (wc, wf), window_px, 4, 1);
    assert_eq!(ref_four.isolated_layer_renders, 4);
    assert_eq!(h_four.pass_count, ref_four.pass_count + 1);
    assert_eq!(w_four.pass_count, ref_four.pass_count + 1);
    assert_eq!(h_four_px, ref_four_px);
    assert_eq!(w_four_px, ref_four_px);

    // Two cards (height 0.75 * small <= small_limit) fit in one atlas under both
    // limits and must keep identical draw counts and byte-equal pixels.
    let (ref_two, ref_two_px) = render_viewport_step(&mut reference, (rc, rf), window_px, 2, 2);
    let (h_two, h_two_px) = render_viewport_step(&mut limited_h, (hc, hf), window_px, 2, 2);
    let (w_two, w_two_px) = render_viewport_step(&mut limited_w, (wc, wf), window_px, 2, 2);
    assert_eq!(h_two.pass_count, ref_two.pass_count);
    assert_eq!(w_two.pass_count, ref_two.pass_count);
    assert_eq!(h_two.draw_calls, ref_two.draw_calls);
    assert_eq!(w_two.draw_calls, ref_two.draw_calls);
    assert_eq!(h_two_px, ref_two_px);
    assert_eq!(w_two_px, ref_two_px);
}
