use std::{rc::Rc, sync::Arc};

use cranpose_app_shell::SurfaceMut;
use cranpose_render_wgpu::WgpuRenderer;
use winit::window::Window;

pub(super) fn dispatch_ime_event(
    surface: &mut SurfaceMut<'_, WgpuRenderer>,
    ime_event: winit::event::Ime,
) {
    use winit::event::Ime;

    match ime_event {
        Ime::Preedit(text, cursor) => {
            surface.on_ime_preedit(&text, cursor);
        }
        Ime::Commit(text) => {
            let _ = surface.on_ime_preedit("", None);
            surface.on_paste(&text);
        }
        Ime::Enabled => {}
        Ime::Disabled => {
            surface.on_ime_preedit("", None);
        }
        Ime::DeleteSurrounding {
            before_bytes,
            after_bytes,
        } => {
            let _ = surface.on_ime_delete_surrounding(before_bytes, after_bytes);
        }
    }
}

pub(super) struct DesktopTextInput {
    window: std::sync::Weak<dyn Window>,
}

impl DesktopTextInput {
    pub(super) fn install(surface: &mut SurfaceMut<'_, WgpuRenderer>, window: &Arc<dyn Window>) {
        surface.set_platform_text_input(Rc::new(Self {
            window: Arc::downgrade(window),
        }));
    }
}

impl cranpose_app_shell::PlatformTextInputHandler for DesktopTextInput {
    fn show_keyboard(&self) {
        use winit::window::{ImeCapabilities, ImeEnableRequest, ImeRequest, ImeRequestData};

        let Some(window) = self.window.upgrade() else {
            return;
        };
        let Some(enable) = ImeEnableRequest::new(ImeCapabilities::new(), ImeRequestData::default())
        else {
            return;
        };
        match window.request_ime_update(ImeRequest::Enable(enable)) {
            Ok(()) | Err(winit::window::ImeRequestError::AlreadyEnabled) => {}
            Err(error) => log::debug!("winit IME enable failed: {error}"),
        }
    }

    fn hide_keyboard(&self) {
        use winit::window::{ImeRequest, ImeRequestError};

        let Some(window) = self.window.upgrade() else {
            return;
        };
        match window.request_ime_update(ImeRequest::Disable) {
            Ok(()) | Err(ImeRequestError::NotEnabled) => {}
            Err(error) => log::debug!("winit IME disable failed: {error}"),
        }
    }
}
