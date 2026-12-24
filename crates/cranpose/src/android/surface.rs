#![expect(unsafe_code, reason = "JNI and NDK calls into the Android system")]

use ndk::native_window::NativeWindow;
use raw_window_handle::{
    AndroidNdkWindowHandle, DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle,
    RawWindowHandle, WindowHandle,
};

#[derive(Debug, thiserror::Error)]
pub(crate) enum AndroidSurfaceError {
    #[error("failed to create Android WGPU surface: {0}")]
    CreateSurface(#[from] wgpu::CreateSurfaceError),
    #[error("failed to find suitable Android WGPU adapter: {0}")]
    RequestAdapter(#[from] wgpu::RequestAdapterError),
    #[error("failed to create Android WGPU device: {0}")]
    RequestDevice(#[from] wgpu::RequestDeviceError),
    #[error("Android WGPU surface reports no supported formats")]
    NoSurfaceFormat,
    #[error("Android WGPU surface reports no supported alpha modes")]
    NoAlphaMode,
    #[error("the window is not free for a new surface: {0}")]
    WindowHeld(#[from] cranpose_render_wgpu::SurfaceHeld),
    #[error("failed to start Android present runtime: {0}")]
    PresentRuntime(String),
}

impl AndroidSurfaceError {
    // Whether a later try on the same window may open a device. The other
    // errors come from the window, and the next window tries again.
    pub(crate) fn may_open_later(&self) -> bool {
        matches!(
            self,
            Self::RequestAdapter(_) | Self::RequestDevice(_) | Self::WindowHeld(_)
        )
    }
}

// The window a surface draws into, kept by the surface itself: wgpu drops
// the swapchain before the handle source, so the window outlives its
// swapchain on whichever thread lets the surface go.
struct SurfaceWindow(NativeWindow);

impl HasWindowHandle for SurfaceWindow {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        let raw = RawWindowHandle::AndroidNdk(AndroidNdkWindowHandle::new(self.0.ptr().cast()));
        // SAFETY: the handle borrows `self`, which holds an acquired
        // reference to the ANativeWindow for as long as the borrow lasts.
        Ok(unsafe { WindowHandle::borrow_raw(raw) })
    }
}

impl HasDisplayHandle for SurfaceWindow {
    fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
        Ok(DisplayHandle::android())
    }
}

pub(crate) fn create_android_wgpu_surface(
    instance: &wgpu::Instance,
    window: NativeWindow,
) -> Result<wgpu::Surface<'static>, AndroidSurfaceError> {
    let surface = instance.create_surface(wgpu::SurfaceTarget::DisplayAndWindow(Box::new(
        SurfaceWindow(window),
    )))?;
    // Each buffer comes back with the frame it presented, so a frame draws
    // only what changed since (`render_surface_texture`).
    surface.keep_presented_images(true);
    Ok(surface)
}
