use std::{
    cell::{Cell, OnceCell},
    rc::Rc,
};

use cranpose::{AppLauncher, AppSettings, GpuContext, GuestView, gpu_context, prelude::*};

use crate::gpu_support::{draw_settled, draw_until_settled, fill, pixel, read_texture};

const SIZE: u32 = 8;

#[test]
fn an_external_texture_shows_each_frame_its_owner_draws() {
    struct Engine {
        gpu: GpuContext,
        texture: wgpu::Texture,
        frame: MutableState<u64>,
    }
    let engine: Rc<OnceCell<Engine>> = Rc::new(OnceCell::new());
    let shared = Rc::clone(&engine);
    let mut view = AppLauncher::new()
        .create_embedded_view(64, 48, 1.0, move || {
            let Some(gpu) = gpu_context() else {
                return;
            };
            let frame = rememberMutableStateOf(|| 1u64);
            let engine = shared.get_or_init(|| Engine {
                texture: gpu.device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("engine frame"),
                    size: wgpu::Extent3d {
                        width: SIZE,
                        height: SIZE,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    texture_binding_view_dimension: None,
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                        | wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                }),
                gpu,
                frame,
            });
            fill(&engine.gpu, &engine.texture, wgpu::Color::RED);
            let external = ExternalTexture::new(
                SIZE,
                SIZE,
                true,
                engine
                    .texture
                    .create_view(&wgpu::TextureViewDescriptor::default()),
            )
            .expect("texture size");
            Box(
                Modifier::empty()
                    .fill_max_size()
                    .padding(8.0)
                    .draw_behind(move |scope| {
                        scope.draw_image_at(
                            Rect::from_size(scope.size()),
                            external.frame(frame.value()),
                            1.0,
                            None,
                        );
                    }),
                BoxSpec::default(),
                || {},
            );
        })
        .expect("GPU embedded component");
    let mut pixels = Vec::new();
    assert!(draw_settled(&mut view, &mut pixels));
    assert_eq!(pixel(&pixels, 64, 32, 24), &[255, 0, 0, 255]);
    assert_ne!(pixel(&pixels, 64, 2, 2), &[255, 0, 0, 255]);

    let engine = engine.get().expect("composed");
    fill(&engine.gpu, &engine.texture, wgpu::Color::BLUE);
    engine.frame.set(2);
    assert!(draw_settled(&mut view, &mut pixels));
    assert_eq!(pixel(&pixels, 64, 32, 24), &[0, 0, 255, 255]);
}

#[test]
fn a_press_reports_whether_the_composition_took_it() {
    let clicks = Rc::new(Cell::new(0));
    let counter = Rc::clone(&clicks);
    let mut view = AppLauncher::new()
        .create_embedded_view(64, 48, 1.0, move || {
            let counter = Rc::clone(&counter);
            Box(
                Modifier::empty()
                    .size(Size::new(20.0, 20.0))
                    .clickable(move |_| counter.set(counter.get() + 1)),
                BoxSpec::default(),
                || {},
            );
        })
        .expect("GPU embedded component");
    let mut pixels = Vec::new();
    view.draw(&mut pixels).expect("first frame");

    let shell = view.shell();
    shell.set_cursor(10.0, 10.0);
    assert!(shell.pointer_pressed());
    shell.pointer_released();
    assert_eq!(clicks.get(), 1);

    shell.set_cursor(50.0, 40.0);
    assert!(!shell.pointer_pressed());
    shell.pointer_released();
    assert_eq!(clicks.get(), 1);
}

// A headset's compositor reads a panel's image as premultiplied alpha, so a panel with rounded
// corners and no background around them shows as that shape.
#[test]
fn a_rounded_box_on_a_transparent_texture_is_a_premultiplied_circle() {
    let held: Rc<OnceCell<GpuContext>> = Rc::new(OnceCell::new());
    let keep = Rc::clone(&held);
    let _host = AppLauncher::new()
        .create_embedded_view(16, 16, 1.0, move || {
            if let Some(gpu) = gpu_context() {
                keep.get_or_init(|| gpu);
            }
        })
        .expect("GPU embedded component");
    let gpu = held.get().expect("a GPU context").clone();
    // A circle of 40 dp at 1.5 pixels to the dp fills the texture
    let side = 60;
    let color = [1.0, 0.5, 0.0];
    for format in [
        wgpu::TextureFormat::Rgba8Unorm,
        wgpu::TextureFormat::Rgba8UnormSrgb,
    ] {
        let mut guest = GuestView::new(&AppSettings::default(), &gpu, format, side, side, 1.5, {
            move || {
                Box(
                    Modifier::empty()
                        .fill_max_size()
                        .background(Color(color[0], color[1], color[2], 1.0))
                        .rounded_corners(20.0),
                    BoxSpec::default(),
                    || {},
                );
            }
        })
        .expect("guest view");
        guest.shell().renderer().set_transparent_background(true);
        let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("circle"),
            size: wgpu::Extent3d {
                width: side,
                height: side,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            texture_binding_view_dimension: None,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        draw_until_settled(&mut guest, |guest| {
            guest.draw(&texture, &view).expect("frame");
            guest.shell().needs_redraw()
        });
        let pixels = read_texture(&gpu, &texture);
        assert_eq!(
            pixel(&pixels, side, 0, 0),
            &[0, 0, 0, 0],
            "{format:?}: outside the circle"
        );
        let middle = pixel(&pixels, side, 30, 30);
        assert_eq!(middle[3], 255, "{format:?}: inside the circle");
        // An edge pixel covers a part of itself. Its color is the circle's times that part,
        // whatever the format encodes. A straight color would be brighter.
        let srgb = format == wgpu::TextureFormat::Rgba8UnormSrgb;
        let edges = pixels
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|texel| texel[3] > 0 && texel[3] < 255)
            .collect::<Vec<_>>();
        assert!(
            !edges.is_empty(),
            "{format:?}: the circle has no edge pixels"
        );
        for edge in edges {
            for channel in 0..3 {
                let covered = linear(middle[channel], srgb) * f32::from(edge[3]) / 255.0;
                assert!(
                    (linear(edge[channel], srgb) - covered).abs() < 0.02,
                    "{format:?}: {edge:?} is not premultiplied against {middle:?}"
                );
            }
        }
    }
}

// The light that a stored channel byte stands for.
fn linear(byte: u8, srgb: bool) -> f32 {
    let value = f32::from(byte) / 255.0;
    if !srgb {
        value
    } else if value <= 0.04045 {
        value / 12.92
    } else {
        ((value + 0.055) / 1.055).powf(2.4)
    }
}

fn gpu_context_for_test() -> GpuContext {
    let held: Rc<OnceCell<GpuContext>> = Rc::new(OnceCell::new());
    let keep = Rc::clone(&held);
    let _host = AppLauncher::new()
        .create_embedded_view(16, 16, 1.0, move || {
            if let Some(gpu) = gpu_context() {
                keep.get_or_init(|| gpu);
            }
        })
        .expect("GPU embedded component");
    held.get().expect("a GPU context").clone()
}

fn solid_target(
    gpu: &GpuContext,
    format: wgpu::TextureFormat,
    side: u32,
    label: &str,
) -> (wgpu::Texture, wgpu::TextureView) {
    let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: side,
            height: side,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        texture_binding_view_dimension: None,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    (texture, view)
}

fn solid_guest(
    gpu: &GpuContext,
    format: wgpu::TextureFormat,
    side: u32,
    color: Color,
) -> GuestView {
    GuestView::new(
        &AppSettings::default(),
        gpu,
        format,
        side,
        side,
        1.0,
        move || {
            Box(
                Modifier::empty().fill_max_size().background(color),
                BoxSpec::default(),
                || {},
            );
        },
    )
    .expect("guest view")
}

#[test]
fn mark_dirty_repaints_fresh_surface_without_size_or_visibility_change() {
    let gpu = gpu_context_for_test();
    let format = wgpu::TextureFormat::Rgba8UnormSrgb;
    let side = 32;
    let mut guest = solid_guest(&gpu, format, side, Color(0.2, 0.7, 0.9, 1.0));
    let (first_tex, first_view) = solid_target(&gpu, format, side, "first");
    draw_until_settled(&mut guest, |guest| {
        guest.draw(&first_tex, &first_view).expect("first frame");
        guest.shell().needs_redraw()
    });
    assert!(
        !guest.draw(&first_tex, &first_view).expect("idle frame"),
        "settled view draws nothing while nothing changed"
    );

    // Same size, same density and already visible (as when Android replaces a
    // keyboard SurfaceView across an app switch while the IME stays open):
    // mark_dirty must force a full paint into the fresh blank target.
    let (fresh_tex, fresh_view) = solid_target(&gpu, format, side, "fresh");
    assert!(!guest.resize(side, side, 1.0).expect("same-size resize"));
    guest.set_visible(true);
    guest.shell().renderer().note_surface_reconfigured();
    guest.shell().renderer().release_kept_copy();
    guest.mark_dirty();
    assert!(
        guest
            .draw(&fresh_tex, &fresh_view)
            .expect("repainted frame"),
        "mark_dirty must redraw into a freshly allocated target"
    );
    let pixels = read_texture(&gpu, &fresh_tex);
    let middle = pixel(&pixels, side, 16, 16);
    assert!(
        middle[1] > 140 && middle[2] > 200 && middle[3] == 255,
        "fresh target stayed blank instead of painting scene: {middle:?}"
    );
}

#[test]
fn hiding_and_reshowing_repaints_a_fresh_target_whole() {
    let gpu = gpu_context_for_test();
    let format = wgpu::TextureFormat::Rgba8UnormSrgb;
    let side = 32;
    let mut guest = solid_guest(&gpu, format, side, Color(0.9, 0.3, 0.2, 1.0));
    let (first_tex, first_view) = solid_target(&gpu, format, side, "first");
    draw_until_settled(&mut guest, |guest| {
        guest.draw(&first_tex, &first_view).expect("first frame");
        guest.shell().needs_redraw()
    });
    assert!(guest.is_visible());

    guest.set_visible(false);
    assert!(!guest.is_visible());
    let (hidden_tex, hidden_view) = solid_target(&gpu, format, side, "hidden");
    assert!(
        !guest.draw(&hidden_tex, &hidden_view).expect("hidden frame"),
        "hidden view must not draw"
    );

    guest.set_visible(true);
    assert!(guest.is_visible());
    guest.shell().renderer().note_surface_reconfigured();
    guest.shell().renderer().release_kept_copy();
    guest.mark_dirty();
    let (shown_tex, shown_view) = solid_target(&gpu, format, side, "shown");
    assert!(
        guest.draw(&shown_tex, &shown_view).expect("reshown frame"),
        "reshown view must paint whole into target"
    );
    let pixels = read_texture(&gpu, &shown_tex);
    let middle = pixel(&pixels, side, 16, 16);
    assert!(
        middle[0] > 200 && middle[3] == 255,
        "reshown target stayed blank: {middle:?}"
    );
}

fn destroyed_external_texture(gpu: &GpuContext) -> ExternalTexture {
    let descriptor = cranpose::texture_2d_descriptor(
        Some("guest-destroyed-fault"),
        (2, 2),
        wgpu::TextureFormat::Rgba8Unorm,
        wgpu::TextureUsages::TEXTURE_BINDING,
    );
    let destroyed = gpu.device.create_texture(&descriptor);
    let view = destroyed.create_view(&wgpu::TextureViewDescriptor::default());
    let external = ExternalTexture::new(2, 2, true, view).expect("2x2 external texture");
    destroyed.destroy();
    external
}

type FaultGuest = (
    GuestView,
    MutableState<bool>,
    Rc<std::cell::RefCell<Option<ExternalTexture>>>,
);

fn faultable_guest(gpu: &GpuContext, format: wgpu::TextureFormat, side: u32) -> FaultGuest {
    let fault_active: Rc<OnceCell<MutableState<bool>>> = Rc::new(OnceCell::new());
    let fault_texture: Rc<std::cell::RefCell<Option<ExternalTexture>>> =
        Rc::new(std::cell::RefCell::new(None));
    let flag_for_ui = Rc::clone(&fault_active);
    let tex_for_ui = Rc::clone(&fault_texture);
    let guest = GuestView::new(
        &AppSettings::default(),
        gpu,
        format,
        side,
        side,
        1.0,
        move || {
            let active = rememberMutableStateOf(|| false);
            flag_for_ui.get_or_init(|| active);
            let texture = active.get().then(|| tex_for_ui.borrow().clone()).flatten();
            Box(
                Modifier::empty()
                    .fill_max_size()
                    .background(Color(0.2, 0.5, 0.8, 1.0))
                    .draw_behind(move |scope| {
                        if let Some(external) = &texture {
                            scope.draw_image_at(
                                Rect::from_size(scope.size()),
                                external.frame(1),
                                1.0,
                                None,
                            );
                        }
                    }),
                BoxSpec::default(),
                || {},
            );
        },
    )
    .expect("guest view");
    let active = *fault_active.get().expect("fault flag initialized");
    (guest, active, fault_texture)
}

#[test]
fn frame_schedule_preserves_dirty_and_retry_demand_until_drawn() {
    let gpu = gpu_context_for_test();
    let format = wgpu::TextureFormat::Rgba8UnormSrgb;
    let side = 32;
    let (mut guest, active, fault_texture) = faultable_guest(&gpu, format, side);
    assert!(
        guest.frame_schedule().needs_frame,
        "a freshly created GuestView must advertise its initial frame"
    );
    let (target_tex, target_view) = solid_target(&gpu, format, side, "schedule");
    draw_until_settled(&mut guest, |guest| {
        guest.draw(&target_tex, &target_view).expect("initial draw");
        guest.frame_schedule().needs_frame
    });
    assert!(
        !guest.frame_schedule().needs_frame,
        "a settled GuestView should not request another frame"
    );
    assert!(
        !guest.resize(side, side, 2.0).expect("density resize"),
        "density-only resize keeps pixel size"
    );
    assert!(
        guest.frame_schedule().needs_frame,
        "density resize must keep retry demand in frame_schedule"
    );
    guest.set_visible(false);
    assert!(
        !guest.frame_schedule().needs_frame,
        "hidden GuestView must request no frame"
    );
    guest.set_visible(true);
    assert!(
        guest.frame_schedule().needs_frame,
        "becoming visible must restore frame demand in frame_schedule"
    );
    draw_until_settled(&mut guest, |guest| {
        guest.draw(&target_tex, &target_view).expect("reshown draw");
        guest.frame_schedule().needs_frame
    });

    *fault_texture.borrow_mut() = Some(destroyed_external_texture(&gpu));
    active.set(true);
    assert!(
        guest.draw(&target_tex, &target_view).is_err(),
        "sampling a destroyed external texture should report a render error"
    );
    assert!(
        guest.frame_schedule().needs_frame,
        "a failed draw must leave needs_frame set for retry"
    );

    *fault_texture.borrow_mut() = None;
    active.set(false);
    assert!(
        guest
            .draw(&target_tex, &target_view)
            .expect("recovery draw"),
        "clearing the fault should draw the owed frame"
    );
    draw_until_settled(&mut guest, |guest| {
        guest.draw(&target_tex, &target_view).expect("settle draw");
        guest.frame_schedule().needs_frame
    });
    assert!(
        !guest.frame_schedule().needs_frame,
        "frame_schedule should clear once the recovery frame draws"
    );
}

#[test]
fn gpu_context_returns_the_views_context_during_subtree_recomposition() {
    assert!(
        gpu_context().is_none(),
        "gpu_context outside composition must be None"
    );
    let gpu = gpu_context_for_test();
    let format = wgpu::TextureFormat::Rgba8UnormSrgb;
    let tick_slot: Rc<OnceCell<MutableState<u32>>> = Rc::new(OnceCell::new());
    let seen = Rc::new(Cell::new(0u32));
    let seen_match = Rc::new(Cell::new(true));
    let expected = gpu.clone();
    let tick_out = Rc::clone(&tick_slot);
    let seen_ui = Rc::clone(&seen);
    let match_ui = Rc::clone(&seen_match);

    #[composable]
    fn Reader(
        tick: MutableState<u32>,
        expected: GpuContext,
        seen: Rc<Cell<u32>>,
        matched: Rc<Cell<bool>>,
    ) {
        tick.get();
        seen.set(seen.get() + 1);
        if gpu_context().as_ref() != Some(&expected) {
            matched.set(false);
        }
    }

    let mut guest = GuestView::new(
        &AppSettings::default(),
        &gpu,
        format,
        16,
        16,
        1.0,
        move || {
            let tick = rememberMutableStateOf(|| 0u32);
            tick_out.get_or_init(|| tick);
            Reader(
                tick,
                expected.clone(),
                Rc::clone(&seen_ui),
                Rc::clone(&match_ui),
            );
        },
    )
    .expect("guest view");
    assert_eq!(seen.get(), 1, "initial composition reads gpu_context once");
    assert!(seen_match.get(), "initial composition matches view GPU");

    tick_slot.get().expect("tick state").set(1);
    guest.update();
    assert!(
        seen.get() >= 2,
        "updating child state must recompose the reader"
    );
    assert!(
        seen_match.get(),
        "subtree recomposition must still see the view GPU context"
    );
}

#[cfg(all(target_os = "macos", feature = "desktop-shell"))]
#[path = "support/macos_metal_surface.rs"]
mod macos_surface;

#[cfg(all(target_os = "macos", feature = "desktop-shell"))]
#[test]
fn draw_surface_keeps_needs_frame_after_cancellation_and_retries() {
    let side = 32;
    let host = macos_surface::OffscreenSurface::new(side);
    let mut guest = GuestView::new(
        &AppSettings::default(),
        &host.gpu,
        host.format,
        side,
        side,
        1.0,
        || {
            Box(
                Modifier::empty()
                    .fill_max_size()
                    .background(Color(0.2, 0.6, 0.3, 1.0)),
                BoxSpec::default(),
                || {},
            );
        },
    )
    .expect("guest view");

    draw_until_settled(&mut guest, |guest| {
        if guest.update() {
            guest.draw_surface(host.acquire()).expect("initial draw");
        }
        guest.frame_schedule().needs_frame
    });
    assert!(!guest.frame_schedule().needs_frame);

    // Poison the device with one uncaptured validation error so `draw_surface`
    // hits `PresentOutcome::Cancelled(CancelReason::DeviceError)`.
    guest.mark_dirty();
    assert!(guest.update());
    drop(host.gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("deliberate validation error"),
        size: 4,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::UNIFORM,
        mapped_at_creation: false,
    }));
    guest
        .draw_surface(host.acquire())
        .expect("cancelled draw_surface returns Ok");
    assert!(
        guest.frame_schedule().needs_frame,
        "a cancelled draw_surface must retain needs_frame for retry"
    );

    draw_until_settled(&mut guest, |guest| {
        if guest.update() {
            guest.draw_surface(host.acquire()).expect("retry draw");
        }
        guest.frame_schedule().needs_frame
    });
    assert!(
        !guest.frame_schedule().needs_frame,
        "retrying draw_surface after a transient cancellation must clear needs_frame"
    );

    // Destroying the device causes `PresentOutcome::Cancelled(CancelReason::DeviceLost)`.
    guest.mark_dirty();
    assert!(guest.update());
    let frame = host.acquire();
    host.gpu.device.destroy();
    drop(host.gpu.device.poll(wgpu::PollType::wait_indefinitely()));
    guest
        .draw_surface(frame)
        .expect("device-lost draw_surface returns Ok");
    assert!(
        guest.frame_schedule().needs_frame,
        "a device-lost cancellation must keep needs_frame set"
    );
}

#[test]
fn first_present_composes_once_and_preserves_frames_zero_through_three() {
    let compositions = Rc::new(Cell::new(0u32));
    let count = Rc::clone(&compositions);
    let mut view = AppLauncher::new()
        .create_embedded_view(32, 32, 1.0, move || {
            count.set(count.get() + 1);
            let frame = rememberMutableStateOf(|| 0u32);
            LaunchedEffect((), async move |scope| {
                let clock = scope.runtime().frame_clock();
                let mut index = 0u32;
                while index < 3 {
                    clock.next_frame().await;
                    index += 1;
                    frame.set(index);
                }
            });
            let color = match frame.get() {
                0 => Color(1.0, 0.0, 0.0, 1.0),
                1 => Color(0.0, 1.0, 0.0, 1.0),
                2 => Color(0.0, 0.0, 1.0, 1.0),
                _ => Color(1.0, 1.0, 1.0, 1.0),
            };
            Spacer(Modifier::empty().fill_max_size().background(color));
        })
        .expect("GPU embedded component");

    let expected = [
        (1u32, [255u8, 0, 0, 255]),
        (2u32, [0u8, 255, 0, 255]),
        (3u32, [0u8, 0, 255, 255]),
        (4u32, [255u8, 255, 255, 255]),
    ];
    let mut pixels = Vec::new();
    for (step, (expected_compositions, expected_rgba)) in expected.into_iter().enumerate() {
        assert!(
            draw_settled(&mut view, &mut pixels),
            "frame {step} must draw"
        );
        assert_eq!(
            compositions.get(),
            expected_compositions,
            "frame {step} composition count mismatch"
        );
        assert_eq!(
            pixel(&pixels, 32, 16, 16),
            &expected_rgba,
            "frame {step} pixel mismatch"
        );
    }
}

#[test]
fn running_infinite_animation_composes_once_before_first_present_and_starts_at_frame_one() {
    use cranpose_animation::{
        AnimationSpec, RepeatMode, StartOffset, infiniteRepeatable, rememberInfiniteTransition,
    };

    let compositions = Rc::new(Cell::new(0u32));
    let count = Rc::clone(&compositions);
    let latest_fraction = Rc::new(Cell::new(-1.0f32));
    let fraction_sink = Rc::clone(&latest_fraction);
    let mut view = AppLauncher::new()
        .create_embedded_view(64, 16, 1.0, move || {
            count.set(count.get() + 1);
            let transition = rememberInfiniteTransition("startup-sweep");
            let spec = infiniteRepeatable(
                AnimationSpec::linear(100),
                RepeatMode::Restart,
                StartOffset::default(),
            );
            let fraction = transition.animateFloat(0.0, 1.0, spec, "fraction").value();
            fraction_sink.set(fraction);
            Box(
                Modifier::empty()
                    .fill_max_size()
                    .background(Color(0.0, 0.0, 0.0, 1.0)),
                BoxSpec::default(),
                move || {
                    Spacer(
                        Modifier::empty()
                            .fill_max_width_fraction(fraction)
                            .fill_max_height()
                            .background(Color(1.0, 0.0, 0.0, 1.0)),
                    );
                },
            );
        })
        .expect("GPU embedded component");

    let mut pixels = Vec::new();
    assert!(draw_settled(&mut view, &mut pixels));
    assert_eq!(
        compositions.get(),
        1,
        "first present must not recompose before drawing Frame 0"
    );
    assert_eq!(latest_fraction.get(), 0.0);
    assert_eq!(pixel(&pixels, 64, 32, 8), &[0, 0, 0, 255]);

    // Frame 1 anchors the animation's play time at its first frame callback.
    view.shell().update_at_frame_time_nanos(16_666_667);
    assert_eq!(latest_fraction.get(), 0.0);

    // 50 ms later on a 100 ms linear spec lands at fraction 0.5 (left half red, right half black).
    view.shell().update_at_frame_time_nanos(66_666_667);
    assert!(
        (latest_fraction.get() - 0.5).abs() < 1e-4,
        "expected exact 0.5 animation progress after 50ms, got {}",
        latest_fraction.get()
    );
    // 75 ms after Frame 1 lands at fraction 0.75 without shifting start time.
    view.shell().update_at_frame_time_nanos(91_666_667);
    assert!(
        (latest_fraction.get() - 0.75).abs() < 1e-4,
        "expected exact 0.75 animation progress after 75ms, got {}",
        latest_fraction.get()
    );
}
