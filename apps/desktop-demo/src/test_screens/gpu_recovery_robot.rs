use std::{cell::RefCell, rc::Rc};

use cranpose_core::{remember, rememberMutableStateOf, LaunchedEffect, MutableState, SideEffect};
use cranpose_ui::{
    composable, Box, BoxSpec, Button, ButtonSpec, Color, Column, ColumnSpec, LinearArrangement,
    Modifier, Row, RowSpec, Size, Text, TextStyle,
};
use cranpose_ui_graphics::{ExternalTexture, Rect};

#[derive(Clone, Copy, PartialEq, Eq)]
enum FaultPhase {
    Idle,
    Armed,
    Injected,
    Cleared,
}

type TextureSlot = RefCell<Option<(cranpose::GpuContext, wgpu::Texture, ExternalTexture)>>;
type DeviceHistory = RefCell<(Option<cranpose::GpuContext>, u32)>;
type SharedGpu = Rc<RefCell<Option<cranpose::GpuContext>>>;
type SharedExternal = Rc<RefCell<Option<ExternalTexture>>>;

fn swatch_colors() -> [Color; 6] {
    [
        Color::from_rgb_u8(220, 48, 48),
        Color::from_rgb_u8(36, 150, 72),
        Color::from_rgb_u8(38, 102, 214),
        Color::from_rgb_u8(230, 172, 24),
        Color::from_rgb_u8(172, 52, 196),
        Color::from_rgb_u8(20, 168, 184),
    ]
}

fn label_style() -> TextStyle {
    let mut style = TextStyle::default();
    style.span_style.color = Some(Color::BLACK);
    style
}

fn create_sample_texture(device: &wgpu::Device, label: &str) -> (wgpu::Texture, ExternalTexture) {
    let descriptor = cranpose::texture_2d_descriptor(
        Some(label),
        (2, 2),
        wgpu::TextureFormat::Rgba8Unorm,
        wgpu::TextureUsages::TEXTURE_BINDING,
    );
    let texture = device.create_texture(&descriptor);
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    let external = ExternalTexture::new(2, 2, true, view).expect("2x2 external texture is valid");
    (texture, external)
}

fn record_device_generation(history: &DeviceHistory, gpu: Option<&cranpose::GpuContext>) -> u32 {
    let mut guard = history.borrow_mut();
    if let Some(context) = gpu {
        if guard.0.as_ref() != Some(context) {
            guard.0 = Some(context.clone());
            guard.1 = guard.1.saturating_add(1);
        }
    }
    guard.1
}

fn destroy_if_scheduled(
    losses_remaining: MutableState<u32>,
    last_destroyed: &SharedGpu,
    gpu: Option<&cranpose::GpuContext>,
) {
    let remaining = losses_remaining.get();
    if remaining == 0 {
        return;
    }
    let Some(context) = gpu else {
        return;
    };
    let mut destroyed = last_destroyed.borrow_mut();
    if destroyed.as_ref() == Some(context) || !context.device.is_valid() {
        return;
    }
    *destroyed = Some(context.clone());
    losses_remaining.set(remaining - 1);
    context.device.destroy();
}

fn ensure_warm_texture(
    slot: &TextureSlot,
    gpu: Option<&cranpose::GpuContext>,
) -> Option<ExternalTexture> {
    let context = gpu.filter(|context| context.device.is_valid())?;
    let mut guard = slot.borrow_mut();
    let stale = match guard.as_ref() {
        Some((owner, _, _)) => owner != context,
        None => true,
    };
    if stale {
        let (texture, external) = create_sample_texture(&context.device, "gpu-recovery-robot-warm");
        *guard = Some((context.clone(), texture, external));
    }
    guard.as_ref().map(|(_, _, external)| external.clone())
}

fn step_fault_phase(
    fault_phase: MutableState<FaultPhase>,
    gpu: &SharedGpu,
    broken: &SharedExternal,
) {
    match fault_phase.get() {
        FaultPhase::Armed => {
            if let Some(context) = gpu.borrow().as_ref() {
                let (texture, external) =
                    create_sample_texture(&context.device, "gpu-recovery-robot-transient-fault");
                // Sampling a destroyed texture fails during queue submission
                // while leaving the device valid.
                texture.destroy();
                *broken.borrow_mut() = Some(external);
                fault_phase.set(FaultPhase::Injected);
            }
        }
        FaultPhase::Injected => {
            *broken.borrow_mut() = None;
            fault_phase.set(FaultPhase::Cleared);
        }
        FaultPhase::Idle | FaultPhase::Cleared => {}
    }
}

#[composable]
fn ActionButton(label: &'static str, action: impl FnMut() + 'static) {
    Button(
        Modifier::empty()
            .height(44.0)
            .padding_horizontal(12.0)
            .background(Color::from_rgb_u8(220, 228, 240)),
        ButtonSpec::default(),
        action,
        move || {
            Text(label, Modifier::empty(), label_style());
        },
    );
}

#[composable]
fn FaultLabels(phase: FaultPhase) {
    if matches!(phase, FaultPhase::Injected | FaultPhase::Cleared) {
        Text("Error injected", Modifier::empty(), label_style());
    }
    if phase == FaultPhase::Cleared {
        Text("Error cleared", Modifier::empty(), label_style());
    }
}

#[composable(no_skip)]
fn MotionPreview(step: u64, active_texture: Option<ExternalTexture>) {
    let colors = swatch_colors();
    let active_color = colors[(step as usize) % colors.len()];
    let offset_x = ((step * 23) % 180) as f32;
    Row(Modifier::empty(), RowSpec::default(), move || {
        for color in colors {
            Box(
                Modifier::empty()
                    .size(Size::new(28.0, 20.0))
                    .background(color),
                BoxSpec::default(),
                || {},
            );
        }
    });
    Box(
        Modifier::empty()
            .size(Size::new(260.0, 96.0))
            .background(Color::from_rgb_u8(24, 28, 36)),
        BoxSpec::default(),
        move || {
            Box(
                Modifier::empty()
                    .offset(offset_x, 8.0)
                    .size(Size::new(80.0, 80.0))
                    .background(active_color),
                BoxSpec::default(),
                || {},
            );
        },
    );
    if let Some(external) = active_texture {
        Box(
            Modifier::empty()
                .size(Size::new(32.0, 32.0))
                .draw_behind(move |scope| {
                    scope.draw_image_at(
                        Rect::from_size(scope.size()),
                        external.frame(1),
                        1.0,
                        None,
                    );
                }),
            BoxSpec::default(),
            || {},
        );
    }
}

#[composable]
fn RecoveryControls(fault_phase: MutableState<FaultPhase>, losses_remaining: MutableState<u32>) {
    ActionButton("Trigger transient error", move || {
        fault_phase.set(FaultPhase::Armed);
    });
    ActionButton("Lose device once", move || {
        losses_remaining.set(1);
    });
    ActionButton("Lose device 3 times", move || {
        losses_remaining.set(3);
    });
    ActionButton("Lose device 4 times", move || {
        losses_remaining.set(4);
    });
}

#[composable]
pub fn GpuRecoveryRobotScreen() {
    let tick = rememberMutableStateOf(|| 0u64);
    let fault_phase = rememberMutableStateOf(|| FaultPhase::Idle);
    let losses_remaining = rememberMutableStateOf(|| 0u32);
    let broken_texture = remember(|| Rc::new(RefCell::new(None::<ExternalTexture>)));
    let warm_texture = remember(|| TextureSlot::new(None));
    let device_history = remember(|| RefCell::new((None::<cranpose::GpuContext>, 0u32)));
    let last_destroyed = remember(|| Rc::new(RefCell::new(None::<cranpose::GpuContext>)));
    let current_gpu = remember(|| Rc::new(RefCell::new(None::<cranpose::GpuContext>)));
    let gpu = cranpose::gpu_context();
    let generation = device_history.with(|history| record_device_generation(history, gpu.as_ref()));

    let shared_gpu = current_gpu.with(Rc::clone);
    let destroyed_slot = last_destroyed.with(Rc::clone);
    let gpu_for_effect = gpu.clone();
    SideEffect(move || {
        destroy_if_scheduled(losses_remaining, &destroyed_slot, gpu_for_effect.as_ref());
        (*shared_gpu.borrow_mut()).clone_from(&gpu_for_effect);
    });

    let pending_losses = losses_remaining.get() > 0;
    if pending_losses {
        broken_texture.with(|slot| *slot.borrow_mut() = None);
    }
    // Keep one valid external texture drawn during steady frames so the image
    // pipeline is already compiled before the transient submission fault runs.
    let steady_external = (!pending_losses)
        .then(|| warm_texture.with(|slot| ensure_warm_texture(slot, gpu.as_ref())))
        .flatten();

    let ticker_gpu = current_gpu.with(Rc::clone);
    let ticker_broken = broken_texture.with(Rc::clone);
    LaunchedEffect((), async move |scope| loop {
        scope.with_frame_nanos(|_| ()).await;
        tick.set(tick.get().wrapping_add(1));
        step_fault_phase(fault_phase, &ticker_gpu, &ticker_broken);
    });

    let step = tick.get();
    let phase = fault_phase.get();
    let active_texture = broken_texture
        .with(|slot| slot.borrow().clone())
        .or(steady_external);

    Column(
        Modifier::empty()
            .fill_max_size()
            .background(Color::WHITE)
            .padding_each(16.0, 72.0, 16.0, 16.0),
        ColumnSpec::default().vertical_arrangement(LinearArrangement::SpacedBy(8.0)),
        move || {
            Text("GPU recovery robot", Modifier::empty(), label_style());
            Text(
                format!("Device generation: {generation}"),
                Modifier::empty(),
                label_style(),
            );
            RecoveryControls(fault_phase, losses_remaining);
            FaultLabels(phase);
            MotionPreview(step, active_texture.clone());
        },
    );
}
