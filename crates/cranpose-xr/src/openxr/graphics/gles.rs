//! The GL context an OpenXR session draws with, and Cranpose's wgpu device on it.
//!
//! The session and the device share one EGL context, current on the thread that runs the
//! session. On Android the session takes the context as Android's GLES binding names it; off
//! Android, as `XR_MNDX_egl_enable` names it, which Monado offers.
#![expect(unsafe_code, reason = "an OpenXR session on a GL context")]

use std::ffi::c_void;

use cranpose::GpuContext;
use openxr as xr;

use super::{SwapchainFormat, gl_context::GlContext};

// OpenXR's name for the graphics API of this module.
pub(crate) type Api = xr::OpenGlEs;

// A swapchain image: its GL texture name.
type Image = <Api as xr::Graphics>::SwapchainImage;

const GL_SRGB8_ALPHA8: u32 = 0x8C43;
const GL_RGBA8: u32 = 0x8058;
const GL_DEPTH24_STENCIL8: u32 = 0x88F0;

// The session's GL context.
pub(crate) struct Graphics {
    gl: GlContext,
}

impl Graphics {
    // The formats that Cranpose draws, the best first.
    pub(crate) const FORMATS: [SwapchainFormat; 2] = [
        SwapchainFormat {
            api: GL_SRGB8_ALPHA8,
            wgpu: wgpu::TextureFormat::Rgba8UnormSrgb,
        },
        SwapchainFormat {
            api: GL_RGBA8,
            wgpu: wgpu::TextureFormat::Rgba8Unorm,
        },
    ];

    // The depth and stencil format that Cranpose's scenes draw against, which a swapchain holds to
    // hand the scenes' depth to the compositor.
    pub(crate) const DEPTH_FORMAT: Option<SwapchainFormat> = Some(SwapchainFormat {
        api: GL_DEPTH24_STENCIL8,
        wgpu: cranpose::SCENE_DEPTH_FORMAT,
    });

    // Whether an image needs a layout change before the compositor reads it. GL has no layouts.
    pub(crate) const LAYOUT_BARRIERS: bool = false;

    // Whether an image's first row is its top one, which is how wgpu writes it. GL's first row is
    // the bottom one, so the runtime must flip layers that say so.
    pub(crate) const TOP_ROW_FIRST: bool = false;

    // Adds the extension that binds a session to a GL context.
    pub(crate) fn require(
        available: &xr::ExtensionSet,
        extensions: &mut xr::ExtensionSet,
    ) -> Result<(), String> {
        if !available.khr_opengl_es_enable {
            return Err("the OpenXR runtime has no OpenGL ES".into());
        }
        extensions.khr_opengl_es_enable = true;
        #[cfg(not(target_os = "android"))]
        {
            if !available.mndx_egl_enable {
                return Err("the OpenXR runtime takes no EGL context".into());
            }
            extensions.mndx_egl_enable = true;
        }
        Ok(())
    }

    // Makes the context and a wgpu device on it for `system`.
    pub(crate) fn open(
        instance: &xr::Instance,
        system: xr::SystemId,
    ) -> Result<(Self, GpuContext), String> {
        // OpenXR asks for the requirements before a session; GLES 3 meets every runtime's
        instance
            .graphics_requirements::<Api>(system)
            .map_err(|error| format!("OpenXR GLES requirements: {error}"))?;
        let gl = GlContext::new()?;
        let gpu = gl.gpu()?;
        Ok((Self { gl }, gpu))
    }

    // Makes the session that draws on this context. It must end before the context does.
    pub(crate) fn create_session(
        &self,
        instance: &xr::Instance,
        system: xr::SystemId,
    ) -> Result<(xr::Session<Api>, xr::FrameWaiter, xr::FrameStream<Api>), String> {
        #[cfg(target_os = "android")]
        let info = xr::opengles::SessionCreateInfo::Android {
            display: self.gl.display.as_ptr(),
            config: self.gl.config.as_ptr(),
            context: self.gl.context.as_ptr(),
        };
        #[cfg(not(target_os = "android"))]
        let info = {
            let get_proc_address = self
                .gl
                .proc_address("eglGetProcAddress")
                .ok_or("EGL has no eglGetProcAddress")?;
            xr::opengles::SessionCreateInfo::Egl {
                display: self.gl.display.as_ptr(),
                config: self.gl.config.as_ptr(),
                context: self.gl.context.as_ptr(),
                // SAFETY: the address is EGL's `eglGetProcAddress`, whose signature this is.
                get_proc_address: unsafe {
                    std::mem::transmute::<*const c_void, xr::sys::platform::EglGetProcAddressMNDX>(
                        get_proc_address,
                    )
                },
            }
        };
        // SAFETY: the handles are the current EGL context's, which outlives the session.
        unsafe { instance.create_session::<Api>(system, &info) }
            .map_err(|error| format!("OpenXR session: {error}"))
    }

    // The EGL display, as the raw handle that EGL functions of extensions take.
    #[cfg(target_os = "android")]
    pub(crate) fn display(&self) -> *mut c_void {
        self.gl.display()
    }

    // The address of the GL or EGL function `name`, or `None` if the driver lacks it.
    #[cfg(target_os = "android")]
    pub(crate) fn proc_address(&self, name: &str) -> Option<*const c_void> {
        self.gl.proc_address(name)
    }

    // The swapchain image `image`, which the OpenXR runtime keeps, as a wgpu texture of `size` and
    // `format` that wgpu never deletes.
    pub(crate) fn wrap_image(
        device: &wgpu::Device,
        image: Image,
        size: (u32, u32),
        format: wgpu::TextureFormat,
        usage: wgpu::TextureUsages,
    ) -> Result<wgpu::Texture, String> {
        GlContext::wrap_image(device, image, size, format, usage)
    }

    // Readies the image `texture` wraps for the compositor after the commands in `encoder`. GL
    // has no image layouts, so nothing is left to do.
    pub(crate) fn ready_for_release(_encoder: &mut wgpu::CommandEncoder, _texture: &wgpu::Texture) {
    }
}
