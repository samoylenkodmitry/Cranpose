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

type TextureSlot = RefCell<Option<(wgpu::Texture, ExternalTexture)>>;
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

fn destroy_if_repeating(repeat_loss: MutableState<bool>, gpu: Option<&cranpose::GpuContext>) {
    if !repeat_loss.get() {
        return;
    }
    let Some(context) = gpu else {
        return;
    };
    if context.device.is_valid() {
        context.device.destroy();
    }
}

fn ensure_warm_texture(
    slot: &TextureSlot,
    gpu: Option<&cranpose::GpuContext>,
) -> Option<ExternalTexture> {
    let context = gpu.filter(|context| context.device.is_valid())?;
    let mut guard = slot.borrow_mut();
    let (_, external) = guard
        .get_or_insert_with(|| create_sample_texture(&context.device, "gpu-recovery-robot-warm"));
    Some(external.clone())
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
            .height(48.0)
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
pub fn GpuRecoveryRobotScreen() {
    let tick = rememberMutableStateOf(|| 0u64);
    let fault_phase = rememberMutableStateOf(|| FaultPhase::Idle);
    let repeat_loss = rememberMutableStateOf(|| false);
    let broken_texture = remember(|| Rc::new(RefCell::new(None::<ExternalTexture>)));
    let warm_texture = remember(|| RefCell::new(None::<(wgpu::Texture, ExternalTexture)>));
    let current_gpu = remember(|| Rc::new(RefCell::new(None::<cranpose::GpuContext>)));
    let gpu = cranpose::gpu_context();

    let shared_gpu = current_gpu.with(Rc::clone);
    let gpu_for_effect = gpu.clone();
    SideEffect(move || {
        destroy_if_repeating(repeat_loss, gpu_for_effect.as_ref());
        (*shared_gpu.borrow_mut()).clone_from(&gpu_for_effect);
    });

    // Keep one valid external texture drawn during steady frames so the image
    // pipeline is already compiled before the transient submission fault runs.
    let steady_external = (!repeat_loss.get())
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
        ColumnSpec::default().vertical_arrangement(LinearArrangement::SpacedBy(12.0)),
        move || {
            Text("GPU recovery robot", Modifier::empty(), label_style());
            ActionButton("Trigger transient error", move || {
                fault_phase.set(FaultPhase::Armed);
            });
            ActionButton("Lose device repeatedly", move || {
                repeat_loss.set(true);
            });
            FaultLabels(phase);
            MotionPreview(step, active_texture.clone());
        },
    );
}
