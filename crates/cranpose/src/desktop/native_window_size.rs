use std::sync::Arc;

use winit::window::Window;

use crate::native_window::{NativeWindowOptions, WindowState};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct DeclaredSize {
    width: f32,
    height: f32,
}

impl DeclaredSize {
    pub(super) fn from_options(options: &NativeWindowOptions) -> Self {
        Self {
            width: options.width,
            height: options.height,
        }
    }

    // Keep the live OS size while the composition declares the same size, so an
    // external resize stays instead of reverting on the next sync. A change in
    // the declared size updates this record and leaves `requested` intact so the
    // geometry sync resizes the OS window when it differs from `current`.
    pub(super) fn reconcile(
        &mut self,
        current: &NativeWindowOptions,
        requested: &mut NativeWindowOptions,
    ) {
        let next = Self::from_options(requested);
        if next == *self {
            requested.width = current.width;
            requested.height = current.height;
        } else {
            *self = next;
        }
    }
}

pub(super) fn update_native_options_size(
    options: &mut NativeWindowOptions,
    window: &Arc<dyn Window>,
    width: u32,
    height: u32,
) {
    let scale_factor = window.scale_factor() as f32;
    if scale_factor > 0.0 {
        options.width = width.max(1) as f32 / scale_factor;
        options.height = height.max(1) as f32 / scale_factor;
    }
}

pub(super) fn sync_native_window_state_size(
    state: Option<WindowState>,
    previous_size: Option<cranpose_ui::Size>,
    window: &Arc<dyn Window>,
    width: u32,
    height: u32,
) {
    let Some(state) = state else {
        return;
    };
    let Some(previous_size) = previous_size else {
        return;
    };
    if state.size_non_reactive() != previous_size {
        return;
    }
    let scale_factor = window.scale_factor() as f32;
    if scale_factor > 0.0 {
        state.set_size(cranpose_ui::Size::new(
            width.max(1) as f32 / scale_factor,
            height.max(1) as f32 / scale_factor,
        ));
    }
}

#[cfg(test)]
#[path = "tests/native_window_size_tests.rs"]
mod tests;
