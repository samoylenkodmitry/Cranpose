use std::{cell::RefCell, rc::Rc};

use cranpose_app_shell::AppShell;
use cranpose_core::{MutableState, NodeId, location_key, mutableStateOf};
use cranpose_render_common::graph::{LayerNode, ProjectiveTransform, RenderNode};
use cranpose_render_wgpu::{GpuMemoryBudget, WgpuRenderer};
use cranpose_ui::{
    Point,
    text::{Shadow, SpanStyle, TextUnit},
};
use cranpose_ui_graphics::{
    Color, GraphicsLayer, LayerShape, Rect, RenderEffect, RoundedCornerShape,
};

use crate::{
    shared_test_support,
    support::{
        self,
        page::{FramePage, Modifier, Text, TextStyle, composable},
    },
};

const WIDTH: u32 = 320;
const HEIGHT: u32 = 240;

fn blur_scene(cards: u16) -> LayerNode {
    let mut nodes = Vec::with_capacity(usize::from(cards) + 1);
    nodes.push(support::solid_rect(
        Rect {
            x: 0.0,
            y: 0.0,
            width: 320.0,
            height: 240.0,
        },
        Color(0.06, 0.08, 0.11, 1.0),
    ));
    for i in 0..cards {
        let col = i % 4;
        let row = i / 4;
        let mut layer = shared_test_support::layer_node(
            Rect {
                x: 0.0,
                y: 0.0,
                width: 64.0,
                height: 64.0,
            },
            ProjectiveTransform::translation(
                12.0 + f32::from(col) * 74.0,
                12.0 + f32::from(row) * 74.0,
            ),
            GraphicsLayer {
                render_effect: Some(RenderEffect::blur(6.0)),
                clip: true,
                shape: LayerShape::Rounded(RoundedCornerShape::uniform(10.0)),
                ..GraphicsLayer::default()
            },
            vec![support::solid_rect(
                Rect {
                    x: 8.0,
                    y: 8.0,
                    width: 48.0,
                    height: 48.0,
                },
                Color(0.2 + f32::from(i) * 0.06, 0.45, 0.85, 1.0),
            )],
        );
        layer.node_id = Some(NodeId(100 + usize::from(i)));
        nodes.push(RenderNode::Layer(Box::new(layer)));
    }
    support::page_graph(WIDTH, HEIGHT, nodes)
}

#[test]
fn budget_scales_with_process_limit_and_caps_at_desktop_ceiling() {
    assert_eq!(GpuMemoryBudget::from_process_limit(0).bytes(), 0);
    assert_eq!(
        GpuMemoryBudget::from_process_limit(113 * 1024 * 1024).bytes(),
        (113 * 1024 * 1024) / 8,
        "113 MiB iOS extension limit maps to one-eighth of the cap"
    );
    assert_eq!(
        GpuMemoryBudget::from_process_limit(177 * 1024 * 1024).bytes(),
        (177 * 1024 * 1024) / 8,
        "177 MiB iOS extension limit maps to one-eighth of the cap"
    );
    assert_eq!(
        GpuMemoryBudget::from_process_limit(16 * 1024 * 1024 * 1024).bytes(),
        256 * 1024 * 1024,
        "large host RAM caps at the 256 MiB ceiling"
    );
}

#[test]
fn tightening_shared_budget_trims_retained_pools_and_preserves_pixels() {
    let _lock = support::gpu_test_lock();
    let scene = blur_scene(12);
    let mut renderer = support::LockedRenderer::beside_locked().expect("GPU required");
    let mut baseline_frame = None;
    for _ in 0..4 {
        baseline_frame = Some(support::capture_graph(&mut renderer, &scene, WIDTH, HEIGHT));
    }
    let baseline = baseline_frame.expect("captured baseline frame");
    let warmed = renderer.last_frame_stats().expect("warmed frame stats");
    let composition_bytes = u64::from(WIDTH) * u64::from(HEIGHT) * 4;
    let warmed_pooled = warmed.layer_cache_bytes.saturating_add(
        warmed
            .offscreen_pool_bytes
            .saturating_sub(composition_bytes),
    );
    assert!(
        warmed_pooled > 0,
        "warmed blur scene must populate pooled or cached GPU textures: {warmed:?}"
    );

    let half = GpuMemoryBudget::new(warmed_pooled / 2);
    renderer.set_memory_budget(half);
    assert_eq!(
        renderer.memory_budget(),
        half,
        "memory_budget reflects updated limit"
    );
    let half_frame = support::capture_graph(&mut renderer, &scene, WIDTH, HEIGHT);
    let after_half = renderer
        .last_frame_stats()
        .expect("stats after halving shared budget");
    let half_pooled = after_half.layer_cache_bytes.saturating_add(
        after_half
            .offscreen_pool_bytes
            .saturating_sub(composition_bytes),
    );
    assert!(
        half_pooled <= warmed_pooled,
        "halving shared budget must not grow retained pool bytes ({half_pooled} > {warmed_pooled}): {after_half:?}"
    );

    let zero = GpuMemoryBudget::new(0);
    renderer.set_memory_budget(zero);
    let zero_frame = support::capture_graph(&mut renderer, &scene, WIDTH, HEIGHT);
    let after_zero = renderer
        .last_frame_stats()
        .expect("stats under zero shared budget");
    drop(renderer);

    assert_eq!(
        after_zero.layer_cache_bytes, 0,
        "zero shared budget retains no cached layer bytes: {after_zero:?}"
    );
    assert_eq!(
        after_zero.layer_cache_size, 0,
        "zero shared budget retains no cached layers: {after_zero:?}"
    );
    assert!(
        after_zero.offscreen_pool_bytes <= composition_bytes,
        "zero shared budget drops pooled offscreen, transient and idle atlas textures (got {}, composition_bytes={composition_bytes}): {after_zero:?}",
        after_zero.offscreen_pool_bytes
    );

    support::assert_bytes_within(
        "half shared budget preserves rendered picture",
        WIDTH,
        &half_frame.pixels,
        &baseline.pixels,
        1,
    );
    support::assert_bytes_within(
        "zero shared budget preserves rendered picture",
        WIDTH,
        &zero_frame.pixels,
        &baseline.pixels,
        1,
    );
}

fn blurred_text_style(blur_radius: f32) -> TextStyle {
    TextStyle::from_span_style(SpanStyle {
        color: Some(Color::BLACK),
        font_size: TextUnit::Sp(28.0),
        shadow: Some(Shadow {
            color: Color(0.0, 0.0, 0.0, 0.75),
            offset: Point::new(2.0, 2.0),
            blur_radius,
        }),
        ..SpanStyle::default()
    })
}

#[derive(Clone, Copy, PartialEq)]
struct ShadowOverlayStates {
    show_keep: MutableState<bool>,
    show_overlay: MutableState<bool>,
    overlay_text: MutableState<&'static str>,
    overlay_key: MutableState<u32>,
    show_all: MutableState<bool>,
}

#[composable]
fn ShadowOverlayScene(states: ShadowOverlayStates) {
    let style = blurred_text_style(4.0);
    FramePage(WIDTH, HEIGHT, Color(0.9, 0.92, 0.95, 1.0), move || {
        if states.show_keep.get() {
            Text("Keep", Modifier::empty().offset(16.0, 12.0), style.clone());
        }
        if states.show_overlay.get() {
            let text = states.overlay_text.get();
            cranpose_core::key(states.overlay_key.get(), || {
                Text(text, Modifier::empty().offset(16.0, 64.0), style.clone());
            });
        }
        if states.show_all.get() {
            Text(
                "Bravo",
                Modifier::empty().offset(16.0, 116.0),
                style.clone(),
            );
            Text(
                "Charlie",
                Modifier::empty().offset(16.0, 168.0),
                style.clone(),
            );
            Text(
                "Delta",
                Modifier::empty().offset(170.0, 116.0),
                style.clone(),
            );
        }
    });
}

fn open_shadow_overlay_shell() -> (
    std::sync::MutexGuard<'static, ()>,
    AppShell<WgpuRenderer>,
    ShadowOverlayStates,
) {
    let (lock, renderer) = support::headless_renderer_parts().expect("GPU required");
    let slot: Rc<RefCell<Option<ShadowOverlayStates>>> = Rc::new(RefCell::new(None));
    let slot_ref = Rc::clone(&slot);
    let mut shell = AppShell::new(
        renderer,
        location_key(file!(), line!(), column!()),
        move || {
            let states = cranpose_core::remember(|| ShadowOverlayStates {
                show_keep: mutableStateOf(true),
                show_overlay: mutableStateOf(true),
                overlay_text: mutableStateOf("Alpha"),
                overlay_key: mutableStateOf(0),
                show_all: mutableStateOf(false),
            })
            .with(|value| *value);
            *slot_ref.borrow_mut() = Some(states);
            ShadowOverlayScene(states);
        },
    );
    shell.set_viewport(WIDTH as f32, HEIGHT as f32);
    shell.set_buffer_size(WIDTH, HEIGHT);
    shell.update();
    let states = slot.borrow().expect("shadow overlay states initialized");
    (lock, shell, states)
}

#[test]
fn shadow_surfaces_respect_shared_budget_and_prune_on_unmount() {
    let (_lock, mut shell, states) = open_shadow_overlay_shell();

    let (shown_first, _) = support::update_and_capture(&mut shell, WIDTH, HEIGHT);
    assert!(
        shown_first.shadow_surface_bytes > 0,
        "blurred text labels must retain shadow surface bytes: {shown_first:?}"
    );

    states.show_overlay.set(false);
    let (hidden, _) = support::update_and_capture(&mut shell, WIDTH, HEIGHT);
    assert!(
        hidden.shadow_surface_bytes > 0
            && hidden.shadow_surface_bytes < shown_first.shadow_surface_bytes,
        "unmounting the blurred overlay must prune its shadow surface while keeping the sibling \
         (shown={}, hidden={}): {hidden:?}",
        shown_first.shadow_surface_bytes,
        hidden.shadow_surface_bytes
    );
    assert_eq!(
        hidden.blur_passes, 0,
        "unmounting the overlay must not evict the untouched blurred sibling: {hidden:?}"
    );

    let keep_only_bytes = hidden.shadow_surface_bytes;
    let labels = ["One", "Two", "Three", "Four", "Five"];
    for (index, label) in labels.into_iter().enumerate() {
        states
            .overlay_key
            .set(u32::try_from(index).expect("label index fits in u32") + 1);
        states.overlay_text.set(label);
        states.show_overlay.set(true);
        drop(support::update_and_capture(&mut shell, WIDTH, HEIGHT));
        states.show_overlay.set(false);
        let (after_cycle, _) = support::update_and_capture(&mut shell, WIDTH, HEIGHT);
        assert_eq!(
            after_cycle.shadow_surface_bytes, keep_only_bytes,
            "toggle cycle {index} leaked unmounted shadow surface bytes: {after_cycle:?}"
        );
    }

    states.show_keep.set(false);
    let (empty, _) = support::update_and_capture(&mut shell, WIDTH, HEIGHT);
    assert_eq!(
        empty.shadow_surface_bytes, 0,
        "unmounting every blurred label drops cached shadow bytes to zero: {empty:?}"
    );

    states.show_keep.set(true);
    states.show_overlay.set(true);
    states.overlay_text.set("Alpha");
    states.show_all.set(true);
    let (warmed, baseline) = support::update_and_capture(&mut shell, WIDTH, HEIGHT);
    assert!(
        warmed.shadow_surface_bytes > keep_only_bytes,
        "multiple distinct blurred labels must grow cached shadow bytes: {warmed:?}"
    );

    let half = GpuMemoryBudget::new(warmed.shadow_surface_bytes / 2);
    shell.renderer().set_memory_budget(half);
    let (after_half, half_frame) = support::update_and_capture(&mut shell, WIDTH, HEIGHT);
    assert!(
        after_half.shadow_surface_bytes <= half.bytes(),
        "shared memory budget must clamp shadow surface bytes ({} > {}): {after_half:?}",
        after_half.shadow_surface_bytes,
        half.bytes()
    );

    shell.renderer().set_memory_budget(GpuMemoryBudget::new(0));
    let (after_zero, zero_frame) = support::update_and_capture(&mut shell, WIDTH, HEIGHT);
    assert_eq!(
        after_zero.shadow_surface_bytes, 0,
        "zero shared memory budget retains no shadow surface bytes: {after_zero:?}"
    );

    support::assert_bytes_within(
        "clamped shadow budget preserves rendered picture",
        WIDTH,
        &half_frame.pixels,
        &baseline.pixels,
        1,
    );
    support::assert_bytes_within(
        "zero shadow budget preserves rendered picture",
        WIDTH,
        &zero_frame.pixels,
        &baseline.pixels,
        1,
    );
}

#[test]
fn oversized_frame_buffers_reclaim_after_startup_spike() {
    use cranpose_render_common::Renderer as _;

    let _lock = support::gpu_test_lock();
    let mut renderer = support::LockedRenderer::beside_locked().expect("GPU required");
    let device = renderer.try_device().expect("device").clone();
    let (texture, view) = support::swapchain_target(&device, 256, 256);

    let spike_nodes: Vec<_> = (0..16_000)
        .map(|i| {
            let x = ((i % 128) * 2) as f32;
            let y = ((i / 128) * 2) as f32;
            support::solid_rect(
                Rect {
                    x,
                    y,
                    width: 3.0,
                    height: 3.0,
                },
                Color(((i % 7) as f32) / 7.0, 0.4, 0.7, 1.0),
            )
        })
        .collect();
    let spike = support::page_graph(256, 256, spike_nodes);
    renderer.scene_mut().describe(&spike);
    support::draw_settled(&mut renderer, |r| {
        r.render_swapchain_image_for_tests(&texture, &view, 0, 2, false)
    })
    .expect("draw spike frame");
    let _poll = device.poll(wgpu::PollType::wait_indefinitely());
    let after_spike = device
        .generate_allocator_report()
        .map(|report| report.total_allocated_bytes);

    for frame in 1..=130u32 {
        let small = support::page_graph(
            256,
            256,
            vec![support::solid_rect(
                Rect {
                    x: 0.0,
                    y: 0.0,
                    width: 16.0,
                    height: 16.0,
                },
                Color(0.2 + (frame % 2) as f32 * 0.05, 0.5, 0.8, 1.0),
            )],
        );
        renderer.scene_mut().describe(&small);
        support::draw_settled(&mut renderer, |r| {
            r.render_swapchain_image_for_tests(&texture, &view, frame % 2, 2, false)
        })
        .expect("draw small frame");
        // A surface paces its frames, but nothing paces those drawn into a
        // texture: on a loaded host they run ahead of the GPU, and each frame
        // in flight holds a staging chunk.
        let _poll = device.poll(wgpu::PollType::wait_indefinitely());
    }
    // One settled frame after the GPU drains ensures any oversized mapped
    // generation whose `map_async` completed during the poll is collected
    // and pruned before reading the allocator report.
    let final_small = support::page_graph(
        256,
        256,
        vec![support::solid_rect(
            Rect {
                x: 0.0,
                y: 0.0,
                width: 16.0,
                height: 16.0,
            },
            Color(0.25, 0.5, 0.8, 1.0),
        )],
    );
    renderer.scene_mut().describe(&final_small);
    support::draw_settled(&mut renderer, |r| {
        r.render_swapchain_image_for_tests(&texture, &view, 1, 2, false)
    })
    .expect("draw final settled frame");
    let _poll = device.poll(wgpu::PollType::wait_indefinitely());
    let after_steady = device
        .generate_allocator_report()
        .map(|report| report.total_allocated_bytes);
    drop(renderer);

    if let (Some(spike_bytes), Some(steady_bytes)) = (after_spike, after_steady) {
        // The first frame's offscreen target goes by itself, so a smaller sum
        // alone does not show that a buffer shrank.
        assert!(
            steady_bytes < spike_bytes / 2,
            "steady frames after a startup spike must reclaim oversized GPU buffers (spike={spike_bytes} steady={steady_bytes})"
        );
    }
}

// Metal keeps its own blocks and reports none.
#[test]
fn small_resources_reserve_little_beside_their_own_bytes() {
    const MB: u64 = 1024 * 1024;

    let _lock = support::gpu_test_lock();
    let adapter = support::device::headless_adapter(wgpu::Backends::all()).expect("GPU required");
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        memory_hints: wgpu::MemoryHints::Manual {
            suballocated_device_memory_block_size: MB..8 * MB,
        },
        ..Default::default()
    }))
    .expect("a device opens");
    if adapter.get_info().backend != wgpu::Backend::Vulkan {
        return;
    }
    let report = || {
        device
            .generate_allocator_report()
            .expect("Vulkan reports its blocks")
    };
    let idle = report().total_allocated_bytes;
    let buffers: Vec<_> = (0..35)
        .map(|_| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("small"),
                size: 100 * 1024,
                usage: wgpu::BufferUsages::VERTEX,
                mapped_at_creation: false,
            })
        })
        .collect();
    let held = report();
    let small = held.total_allocated_bytes - idle;
    assert!(small >= 35 * 100 * 1024, "every buffer has memory: {small}");
    assert!(
        held.total_reserved_bytes <= held.total_allocated_bytes + 2 * MB,
        "{} bytes reserved for {}",
        held.total_reserved_bytes,
        held.total_allocated_bytes
    );

    drop(buffers);
    // The queue holds a new buffer until it has cleared the padding behind it.
    queue.submit([]);
    let _poll = device.poll(wgpu::PollType::wait_indefinitely());
    let freed = report();
    assert!(
        freed.total_allocated_bytes <= idle,
        "every buffer gives its memory back: {} bytes stay",
        freed.total_allocated_bytes
    );
    assert!(
        freed.total_reserved_bytes + 2 * MB <= held.total_reserved_bytes,
        "empty blocks go back to the driver: {} of {} bytes stay reserved",
        freed.total_reserved_bytes,
        held.total_reserved_bytes
    );
}
