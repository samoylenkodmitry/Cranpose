use std::sync::Once;

use cranpose_ui_graphics::BlendMode;

fn is_blend_mode_supported(mode: BlendMode) -> bool {
    matches!(
        mode,
        BlendMode::Src | BlendMode::SrcOver | BlendMode::DstOut | BlendMode::Plus
    )
}

pub(crate) fn blend_state_for_mode(mode: BlendMode) -> wgpu::BlendState {
    match mode {
        // The target is premultiplied, the shaders' colours are not.
        BlendMode::Src => wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::SrcAlpha,
                dst_factor: wgpu::BlendFactor::Zero,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent::REPLACE,
        },
        BlendMode::DstOut => wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::Zero,
                dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::Zero,
                dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                operation: wgpu::BlendOperation::Add,
            },
        },
        BlendMode::Plus => wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::SrcAlpha,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
        },
        _ => wgpu::BlendState::ALPHA_BLENDING,
    }
}

// The mode that an image or a layer of `mode` draws with. They have no pipeline
// that adds.
pub(crate) fn supported_layer_blend_mode(mode: BlendMode) -> BlendMode {
    if is_blend_mode_supported(mode) && mode != BlendMode::Plus {
        return mode;
    }

    static WARNED: Once = Once::new();
    painted_over(&WARNED, "an image or a layer", mode)
}

// The mode that a shape of `mode` draws with.
pub(crate) fn supported_blend_mode(mode: BlendMode) -> BlendMode {
    if is_blend_mode_supported(mode) {
        return mode;
    }

    static WARNED: Once = Once::new();
    painted_over(&WARNED, "a shape", mode)
}

// The mode of a drawing whose own mode has no pipeline. The first one of its
// kind says so in the log.
#[cold]
#[inline(never)]
fn painted_over(warned: &'static Once, drawing: &str, mode: BlendMode) -> BlendMode {
    warned.call_once(|| {
        log::warn!("BlendMode::{mode:?} is not supported for {drawing}, which paints over instead");
    });
    BlendMode::SrcOver
}
