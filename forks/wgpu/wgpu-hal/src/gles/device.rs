use alloc::{
    borrow::{Cow, ToOwned},
    boxed::Box,
    format,
    string::String,
    string::ToString as _,
    sync::Arc,
    vec,
    vec::Vec,
};
use core::{
    cmp::max,
    convert::TryInto,
    hash::BuildHasher as _,
    num::NonZeroU32,
    ptr,
    sync::atomic::{AtomicUsize, Ordering},
};

use arrayvec::ArrayVec;
use glow::HasContext;
use naga::FastHashMap;
use wgpu_sync::{Mutex, MutexGuard};

use super::{conv, PrivateCapabilities};
use crate::auxil::map_naga_stage;
use crate::TlasInstance;

/// An error importing a texture into the GLES backend.
#[cfg(all(unix, native))]
#[derive(Debug, thiserror::Error)]
pub enum ImportTextureError {
    /// The device reported an error.
    #[error(transparent)]
    Device(#[from] crate::DeviceError),
    /// The descriptor requests an unsupported texture configuration.
    #[error("DMA-BUF GLES import supports only a single-layer, single-sampled 2D texture with one mip level")]
    UnsupportedTextureDescriptor,
    /// An import parameter cannot be represented as EGLint.
    #[error("Import parameter {0} does not fit EGLint")]
    ParameterOutOfRange(&'static str),
    /// The device was not created from an EGL context.
    #[error("GLES device was not created from an EGL context")]
    MissingEglContext,
    /// The device does not expose an EGL display.
    #[error("GLES device does not expose an EGLDisplay")]
    MissingEglDisplay,
    /// A required EXT_IMAGE_DMA_BUF_IMPORT extension is not supported.
    #[error("EXT_IMAGE_DMA_BUF_IMPORT is not supported")]
    MissingImageDmaBufImportExtension,
    /// A required EXT_IMAGE_DMA_BUF_IMPORT_MODIFIERS extension is not supported.
    #[error("EXT_IMAGE_DMA_BUF_IMPORT_MODIFIERS is not supported")]
    MissingImageDmaBufImportModifiersExtension,
    /// A required GL or EGL function is unavailable.
    #[error("GL or EGL entry point {0} is unavailable")]
    MissingEntryPoint(&'static str),
    /// EGL image creation failed.
    #[error("eglCreateImageKHR failed: {0:?}")]
    EglImageCreation(#[source] Option<khronos_egl::Error>),
    /// EGL image destruction failed.
    #[error("eglDestroyImageKHR failed: {0:?}")]
    EglImageDestruction(#[source] Option<khronos_egl::Error>),
    /// GL texture creation failed.
    #[error("Failed to create GL texture: {0}")]
    GlTextureCreation(String),
    /// Failed to bind or configure the imported texture.
    #[error("Failed to bind or configure the imported texture with error {gl_error:#x}")]
    BindAndConfigure { gl_error: u32 },
}

type ShaderStage<'a> = (
    naga::ShaderStage,
    &'a crate::ProgrammableStage<'a, super::ShaderModule>,
);
type NameBindingMap = FastHashMap<String, (super::BindingRegister, u8)>;

/// Writes the GLSL of a stage of a module that naga holds as IR.
pub(crate) type WriteGlsl = fn(
    &glow::Context,
    &crate::NagaShader,
    (
        naga::ShaderStage,
        &crate::ProgrammableStage<super::ShaderModule>,
    ),
    CompilationContext<'_>,
) -> Result<String, crate::PipelineError>;

pub(crate) struct CompilationContext<'a> {
    layout: &'a super::PipelineLayout,
    sampler_map: &'a mut super::SamplerBindMap,
    name_binding_map: &'a mut NameBindingMap,
    immediates_items: &'a mut Vec<naga::back::glsl::ImmediateItem>,
    multiview_mask: Option<NonZeroU32>,
    clip_distance_count: &'a mut u32,
    /// Whether the vertex stage writes `gl_PointSize`: only a pipeline that
    /// draws points needs it, and WebGL counts it against the varyings.
    force_point_size: bool,
    /// The vertex inputs and fragment outputs whose location the stage's text
    /// does not name: the program binds them before it links.
    varyings: &'a mut Vec<(naga::ShaderStage, String, u32)>,
}

impl CompilationContext<'_> {
    fn consume_reflection(
        self,
        module: &naga::Module,
        ep_info: &naga::valid::FunctionInfo,
        reflection_info: naga::back::glsl::ReflectionInfo,
        naga_stage: naga::ShaderStage,
    ) {
        for (handle, var) in module.global_variables.iter() {
            if ep_info[handle].is_empty() {
                continue;
            }
            let register = match var.space {
                naga::AddressSpace::Uniform => super::BindingRegister::UniformBuffers,
                naga::AddressSpace::Storage { .. } => super::BindingRegister::StorageBuffers,
                _ => continue,
            };

            let br = var.binding.as_ref().unwrap();
            let slot = self.layout.get_slot(br);

            let name = match reflection_info.uniforms.get(&handle) {
                Some(name) => name.clone(),
                None => continue,
            };
            log::trace!(
                "Rebind buffer: {:?} -> {}, register={:?}, slot={}",
                var.name.as_ref(),
                name,
                register,
                slot
            );
            self.name_binding_map.insert(name, (register, slot));
        }

        for (name, mapping) in reflection_info.texture_mapping {
            let var = &module.global_variables[mapping.texture];
            let register = match module.types[var.ty].inner {
                naga::TypeInner::Image {
                    class: naga::ImageClass::Storage { .. },
                    ..
                } => super::BindingRegister::Images,
                _ => super::BindingRegister::Textures,
            };

            let tex_br = var.binding.as_ref().unwrap();
            let texture_linear_index = self.layout.get_slot(tex_br);

            self.name_binding_map
                .insert(name, (register, texture_linear_index));
            if let Some(sampler_handle) = mapping.sampler {
                let sam_br = module.global_variables[sampler_handle]
                    .binding
                    .as_ref()
                    .unwrap();
                let sampler_linear_index = self.layout.get_slot(sam_br);
                self.sampler_map[texture_linear_index as usize] = Some(sampler_linear_index);
            }
        }

        for (name, location) in reflection_info.varying {
            assert_eq!(location.index, 0);
            self.varyings.push((naga_stage, name, location.location));
        }

        *self.immediates_items = reflection_info.immediates_items;

        if naga_stage == naga::ShaderStage::Vertex {
            *self.clip_distance_count = reflection_info.clip_distance_count;
        }
    }

    /// Binds the names a template's GLSL gives its resources, as
    /// `consume_reflection` binds those of GLSL naga writes.
    fn consume_template(self, template: &crate::GlslTemplate) {
        for block in template.blocks {
            let register = if block.storage {
                super::BindingRegister::StorageBuffers
            } else {
                super::BindingRegister::UniformBuffers
            };
            let slot = self.layout.get_slot(&block.binding);
            self.name_binding_map
                .insert(block.name.to_owned(), (register, slot));
        }
        for texture in template.textures {
            let register = if texture.storage {
                super::BindingRegister::Images
            } else {
                super::BindingRegister::Textures
            };
            let texture_linear_index = self.layout.get_slot(&texture.binding);
            self.name_binding_map
                .insert(texture.name.to_owned(), (register, texture_linear_index));
            if let Some(sampler) = texture.sampler {
                self.sampler_map[texture_linear_index as usize] =
                    Some(self.layout.get_slot(&sampler));
            }
        }
        for &(name, location) in template.varyings {
            self.varyings
                .push((template.stage, name.to_owned(), location));
        }
        if template.stage == naga::ShaderStage::Vertex {
            *self.clip_distance_count = template.clip_distance_count;
        }
    }
}

/// Binds a vertex input or fragment output `name` to its `location`.
fn bind_varying(
    gl: &glow::Context,
    program: glow::Program,
    naga_stage: naga::ShaderStage,
    name: &str,
    location: u32,
) {
    match naga_stage {
        naga::ShaderStage::Vertex => unsafe { gl.bind_attrib_location(program, location, name) },
        naga::ShaderStage::Fragment => unsafe {
            gl.bind_frag_data_location(program, location, name)
        },
        naga::ShaderStage::Compute => {}
        naga::ShaderStage::Task
        | naga::ShaderStage::Mesh
        | naga::ShaderStage::RayGeneration
        | naga::ShaderStage::AnyHit
        | naga::ShaderStage::ClosestHit
        | naga::ShaderStage::Miss => unreachable!(),
    }
}

impl super::Device {
    /// Reads the link of every program whose link no submission read yet, and
    /// includes links finished since the previous call (by
    /// `render_pipeline_is_ready` or `Queue::submit`).
    /// When the context supports `KHR_parallel_shader_compile`, programs still
    /// linking on background threads are left unread instead of blocking the
    /// caller, and counted in [`crate::ProgramLinks::linking`].
    pub fn read_program_links(&self) -> crate::ProgramLinks {
        if self.shared.unreported_links.load(Ordering::Acquire) == 0 {
            return crate::ProgramLinks::default();
        }
        let gl = &self.shared.context.lock();
        let mut progress = crate::ProgramLinks::default();
        if self.shared.unread_links.load(Ordering::Relaxed) != 0 {
            let mode = if self.has_parallel_shader_compile() {
                LinkReadMode::NonBlocking
            } else {
                LinkReadMode::Blocking
            };
            for program in self.shared.program_cache.lock().values() {
                // SAFETY: the context is current while `gl` holds its lock.
                match unsafe { program.try_read_link(gl, &self.shared.unread_links, None, mode) } {
                    LinkStatus::Ready => {}
                    LinkStatus::Linking => progress.linking += 1,
                    LinkStatus::JustFinished => progress.read += 1,
                }
            }
        }
        progress.read += self.shared.completed_links.swap(0, Ordering::Relaxed);
        if progress.read != 0 {
            self.shared
                .unreported_links
                .fetch_sub(progress.read, Ordering::Release);
        }
        progress
    }

    /// Leaves every link that no one read yet to [`Self::read_program_links`]:
    /// until then its program is not ready, and no submission reads the link
    /// except one that draws with the program. For a context that lacks
    /// parallel shader compilation, whose caller places a fence behind the
    /// links and reads them once it has passed.
    pub fn defer_program_links(&self) {
        if self.shared.unread_links.load(Ordering::Acquire) == 0 {
            return;
        }
        for program in self.shared.program_cache.lock().values() {
            program.link.lock().reader = super::LinkReader::Caller;
        }
    }

    /// How many programs that the page linked before this backend started no
    /// pipeline took yet. A pipeline made of such a program starts no link.
    pub fn programs_linked_ahead(&self) -> u32 {
        #[cfg(webgl)]
        return self.shared.context.programs_linked_ahead();
        #[cfg(not(webgl))]
        0
    }

    /// Whether the GL context supports non-blocking link completion checks
    /// (`KHR_parallel_shader_compile` / `ARB_parallel_shader_compile`).
    pub fn has_parallel_shader_compile(&self) -> bool {
        self.shared
            .private_caps
            .contains(PrivateCapabilities::PARALLEL_SHADER_COMPILE)
    }

    /// Whether `pipeline` can draw without stalling on a background link.
    /// When the context lacks parallel shader compilation, `false` only until
    /// a link left to [`Self::defer_program_links`] is read.
    pub fn render_pipeline_is_ready(&self, pipeline: &super::RenderPipeline) -> bool {
        if !self.has_parallel_shader_compile() {
            return self.shared.unread_links.load(Ordering::Acquire) == 0
                || !pipeline.inner.is_deferred();
        }
        if pipeline.inner.is_linked() {
            return true;
        }
        let gl = &self.shared.context.lock();
        // SAFETY: the context is current while `gl` holds its lock.
        let status = unsafe {
            pipeline.inner.try_read_link(
                gl,
                &self.shared.unread_links,
                Some(&self.shared.completed_links),
                LinkReadMode::NonBlocking,
            )
        };
        status != LinkStatus::Linking
    }

    /// Result of `gl.get_parameter_i32_slice(glow::MAX_VIEWPORT_DIMS, ...)`,
    /// queried once when the adapter is exposed.
    pub fn max_viewport_dims(&self) -> [u32; 2] {
        self.shared.max_viewport_dims
    }

    /// # Safety
    ///
    /// - `name` must be created respecting `desc`
    /// - `name` must be a texture
    /// - If `drop_callback` is [`None`], wgpu-hal will take ownership of the texture. If
    ///   `drop_callback` is [`Some`], the texture must be valid until the callback is called.
    #[cfg(any(native, Emscripten))]
    pub unsafe fn texture_from_raw(
        &self,
        name: NonZeroU32,
        desc: &crate::TextureDescriptor,
        drop_callback: Option<crate::DropCallback>,
    ) -> super::Texture {
        super::Texture {
            inner: super::TextureInner::Texture {
                raw: glow::NativeTexture(name),
                target: super::Texture::get_info_from_desc(desc),
            },
            drop_guard: crate::DropGuard::from_option(drop_callback),
            mip_level_count: desc.mip_level_count,
            array_layer_count: desc.array_layer_count(),
            format: desc.format,
            format_desc: self.shared.describe_texture_format(desc.format),
            copy_size: desc.copy_extent(),
        }
    }

    /// # Safety
    ///
    /// - `name` must be created respecting `desc`
    /// - `name` must be a renderbuffer
    /// - If `drop_callback` is [`None`], wgpu-hal will take ownership of the renderbuffer. If
    ///   `drop_callback` is [`Some`], the renderbuffer must be valid until the callback is called.
    #[cfg(any(native, Emscripten))]
    pub unsafe fn texture_from_raw_renderbuffer(
        &self,
        name: NonZeroU32,
        desc: &crate::TextureDescriptor,
        drop_callback: Option<crate::DropCallback>,
    ) -> super::Texture {
        super::Texture {
            inner: super::TextureInner::Renderbuffer {
                raw: glow::NativeRenderbuffer(name),
            },
            drop_guard: crate::DropGuard::from_option(drop_callback),
            mip_level_count: desc.mip_level_count,
            array_layer_count: desc.array_layer_count(),
            format: desc.format,
            format_desc: self.shared.describe_texture_format(desc.format),
            copy_size: desc.copy_extent(),
        }
    }

    /// Imports a single-plane DMA-BUF as a GLES `GL_TEXTURE_2D` without copying.
    /// `None` for `drm_modifier` requests an implicit layout.
    /// The supplied FD is closed on both success and failure. The EGL image is
    /// destroyed after binding; the GL texture retains the imported storage.
    ///
    /// # Errors
    ///
    /// Returns [`ImportTextureError`] if the texture configuration is unsupported,
    /// an import parameter does not fit EGLint, required EGL resources, extensions
    /// or entry points are unavailable, or a GL or EGL operation fails.
    ///
    /// # Safety
    ///
    /// - `fd`, `drm_format`, `stride`, `offset` and `drm_modifier` must describe
    ///   the same DMA-BUF allocation.
    /// - `desc` must be valid (consider calling `wgpu_core::Device::validate_texture_descriptor`)
    ///   and must accurately describe the texture being imported (including `drm_format`)
    /// - Only one 2D plane, one array layer, one mip level and one sample are
    ///   currently supported.
    /// - Synchronization with the DMA-BUF producer must be handled separately.
    #[cfg(all(unix, native))]
    pub unsafe fn texture_from_dmabuf_fd(
        &self,
        fd: std::os::fd::OwnedFd,
        desc: &crate::TextureDescriptor,
        drm_format: u32,
        drm_modifier: Option<u64>,
        stride: u64,
        offset: u64,
    ) -> Result<super::Texture, ImportTextureError> {
        use core::ffi::c_void;
        use core::ptr;
        use glow::HasContext as _;
        use std::os::fd::AsRawFd as _;

        const LINUX_DMA_BUF_EXT: khronos_egl::Enum = 0x3270;
        const LINUX_DRM_FOURCC_EXT: khronos_egl::Int = 0x3271;
        const DMA_BUF_PLANE0_FD_EXT: khronos_egl::Int = 0x3272;
        const DMA_BUF_PLANE0_OFFSET_EXT: khronos_egl::Int = 0x3273;
        const DMA_BUF_PLANE0_PITCH_EXT: khronos_egl::Int = 0x3274;
        const DMA_BUF_PLANE0_MODIFIER_LO_EXT: khronos_egl::Int = 0x3443;
        const DMA_BUF_PLANE0_MODIFIER_HI_EXT: khronos_egl::Int = 0x3444;

        let context = self.context();
        let raw_texture = {
            // Release the context lock once the GL import operations are complete.
            let gl = context.lock();
            let error = unsafe { gl.get_error() };
            if error != glow::NO_ERROR {
                log::warn!("Pre-existing GL error blocks DMA-BUF texture import: {error:#x}");
                return Err(ImportTextureError::Device(crate::DeviceError::Unexpected));
            }

            if desc.dimension != wgt::TextureDimension::D2
                || desc.size.depth_or_array_layers != 1
                || desc.mip_level_count != 1
                || desc.sample_count != 1
                || desc.format.is_multi_planar_format()
            {
                return Err(ImportTextureError::UnsupportedTextureDescriptor);
            }

            let width = i32::try_from(desc.size.width)
                .map_err(|_| ImportTextureError::ParameterOutOfRange("width"))?;

            let height = i32::try_from(desc.size.height)
                .map_err(|_| ImportTextureError::ParameterOutOfRange("height"))?;

            let stride = i32::try_from(stride)
                .map_err(|_| ImportTextureError::ParameterOutOfRange("stride"))?;

            let offset = i32::try_from(offset)
                .map_err(|_| ImportTextureError::ParameterOutOfRange("offset"))?;

            let drm_format = i32::try_from(drm_format)
                .map_err(|_| ImportTextureError::ParameterOutOfRange("drm_format"))?;

            let egl = context
                .egl_instance()
                .ok_or(ImportTextureError::MissingEglContext)?;

            let display = *context
                .raw_display()
                .ok_or(ImportTextureError::MissingEglDisplay)?;

            let caps = self.shared.private_caps;
            if !caps.contains(PrivateCapabilities::EGL_IMAGE_DMA_BUF_IMPORT) {
                return Err(ImportTextureError::MissingImageDmaBufImportExtension);
            }

            if drm_modifier.is_some()
                && !caps.contains(PrivateCapabilities::EGL_IMAGE_DMA_BUF_IMPORT_MODIFIERS)
            {
                return Err(ImportTextureError::MissingImageDmaBufImportModifiersExtension);
            }

            let create_image: unsafe extern "system" fn(
                display: *mut c_void,
                context: *mut c_void,
                target: u32,
                buffer: *mut c_void,
                attributes: *const i32,
            ) -> *mut c_void = {
                let address = egl
                    .get_proc_address("eglCreateImageKHR")
                    .ok_or(ImportTextureError::MissingEntryPoint("eglCreateImageKHR"))?;

                unsafe { core::mem::transmute(address) }
            };

            let destroy_image: unsafe extern "system" fn(
                display: *mut c_void,
                image: *mut c_void,
            ) -> u32 = {
                let address = egl
                    .get_proc_address("eglDestroyImageKHR")
                    .ok_or(ImportTextureError::MissingEntryPoint("eglDestroyImageKHR"))?;

                unsafe { core::mem::transmute(address) }
            };

            let image_target_texture: unsafe extern "system" fn(target: u32, image: *mut c_void) = {
                let address = egl.get_proc_address("glEGLImageTargetTexture2DOES").ok_or(
                    ImportTextureError::MissingEntryPoint("glEGLImageTargetTexture2DOES"),
                )?;

                unsafe { core::mem::transmute(address) }
            };

            let mut attributes = vec![
                khronos_egl::WIDTH,
                width,
                khronos_egl::HEIGHT,
                height,
                LINUX_DRM_FOURCC_EXT,
                drm_format,
                DMA_BUF_PLANE0_FD_EXT,
                fd.as_raw_fd(),
                DMA_BUF_PLANE0_OFFSET_EXT,
                offset,
                DMA_BUF_PLANE0_PITCH_EXT,
                stride,
            ];

            if let Some(modifier) = drm_modifier {
                let modifier_low = modifier as u32;
                let modifier_high = (modifier >> 32) as u32;

                attributes.extend_from_slice(&[
                    DMA_BUF_PLANE0_MODIFIER_LO_EXT,
                    modifier_low as i32,
                    DMA_BUF_PLANE0_MODIFIER_HI_EXT,
                    modifier_high as i32,
                ]);
            }

            attributes.push(khronos_egl::NONE);

            let egl_image = unsafe {
                create_image(
                    display.as_ptr(),
                    ptr::null_mut(),
                    LINUX_DMA_BUF_EXT,
                    ptr::null_mut(),
                    attributes.as_ptr(),
                )
            };

            if egl_image.is_null() {
                /*
                 * EGL never takes ownership of the fd. OwnedFd closes it
                 * automatically when this function returns.
                 */
                return Err(ImportTextureError::EglImageCreation(egl.get_error()));
            }

            let raw_texture = match unsafe { gl.create_texture() } {
                Ok(texture) => texture,
                Err(error) => {
                    if unsafe { destroy_image(display.as_ptr(), egl_image) } == 0 {
                        log::error!(
                            "eglDestroyImageKHR failed after GL texture creation failure: {:?}",
                            egl.get_error()
                        );
                    }

                    return Err(ImportTextureError::GlTextureCreation(error));
                }
            };

            let gl_error = unsafe {
                let mut error = gl.get_error();
                if error == glow::NO_ERROR {
                    gl.bind_texture(glow::TEXTURE_2D, Some(raw_texture));
                    error = gl.get_error();
                }

                if error == glow::NO_ERROR {
                    image_target_texture(glow::TEXTURE_2D, egl_image);
                    error = gl.get_error();
                }

                if error == glow::NO_ERROR {
                    gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_BASE_LEVEL, 0);
                    error = gl.get_error();
                }

                if error == glow::NO_ERROR {
                    gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAX_LEVEL, 0);
                    error = gl.get_error();
                }

                if error == glow::NO_ERROR {
                    gl.bind_texture(glow::TEXTURE_2D, None);
                    error = gl.get_error();
                }

                error
            };

            if gl_error != glow::NO_ERROR {
                unsafe {
                    gl.delete_texture(raw_texture);
                }

                if unsafe { destroy_image(display.as_ptr(), egl_image) } == 0 {
                    log::error!(
                        "eglDestroyImageKHR failed after GL texture import failure: {:?}",
                        egl.get_error()
                    );
                }

                return Err(ImportTextureError::BindAndConfigure { gl_error });
            }

            // The GL texture retains the image storage, so the EGLImage is no longer needed.
            if unsafe { destroy_image(display.as_ptr(), egl_image) } == 0 {
                let error = egl.get_error();
                unsafe { gl.delete_texture(raw_texture) };
                return Err(ImportTextureError::EglImageDestruction(error));
            }

            raw_texture
        };

        Ok(unsafe { self.texture_from_raw(raw_texture.0, desc, None) })
    }

    /// Wrap an existing `WebGlTexture` as a wgpu-hal texture, without copying.
    ///
    /// The handle is always externally owned: unlike `texture_from_raw` (the
    /// native import), where a [`None`] callback transfers ownership of the raw GL name,
    /// wgpu-hal never deletes a `WebGlTexture` — it is a GC-managed JS handle,
    /// like the `GpuTexture`s the WebGPU backend wraps. If `drop_callback` is
    /// [`Some`], it fires once wgpu-hal is done with the handle; deleting the
    /// texture at that point, if desired, is the callback's job.
    ///
    /// `view_dimension` selects the texture's bind target (`D2` →
    /// `TEXTURE_2D`, `D2Array` → `TEXTURE_2D_ARRAY`, `Cube` →
    /// `TEXTURE_CUBE_MAP`, `D3` → `TEXTURE_3D`) and must match the type
    /// `handle` was created as; it cannot be inferred from `desc`.
    ///
    /// `handle` must have been created by this device's
    /// `WebGl2RenderingContext`, match `desc`, and stay valid until wgpu-hal
    /// is done with it. Violations yield GL errors rather than memory
    /// unsafety, which is why this method is not `unsafe`.
    #[cfg(webgl)]
    pub fn texture_from_webgl_handle(
        &self,
        handle: web_sys::WebGlTexture,
        desc: &crate::TextureDescriptor,
        view_dimension: wgt::TextureViewDimension,
        drop_callback: Option<crate::DropCallback>,
    ) -> super::Texture {
        assert_eq!(
            view_dimension.compatible_texture_dimension(),
            desc.dimension,
            "view_dimension {view_dimension:?} is incompatible with the descriptor's dimension",
        );

        // SAFETY: glow marks this `unsafe` as it does all GL entry points, but
        // it only inserts the handle into glow's slotmap; every later use of
        // the key goes through browser-validated WebGL calls.
        let raw = unsafe { self.shared.context.lock().register_external_texture(handle) };

        super::Texture {
            inner: super::TextureInner::Texture {
                raw,
                target: super::Texture::target_for_view_dimension(view_dimension),
            },
            // Always a guard, even without a callback: its presence is what
            // marks the handle as externally owned in `destroy_texture`.
            drop_guard: Some(crate::DropGuard::external(drop_callback)),
            mip_level_count: desc.mip_level_count,
            array_layer_count: desc.array_layer_count(),
            format: desc.format,
            format_desc: self.shared.describe_texture_format(desc.format),
            copy_size: desc.copy_extent(),
        }
    }

    /// Borrow the underlying `WebGlTexture` for a wgpu-hal texture, if it is a
    /// plain GL texture on the WebGL backend.
    ///
    /// Works for both normally-created textures and textures imported via
    /// [`Self::texture_from_webgl_handle`]. Returns `None` for renderbuffers /
    /// framebuffers or if the glow slot is dead.
    #[cfg(webgl)]
    pub fn webgl_texture_handle(&self, texture: &super::Texture) -> Option<web_sys::WebGlTexture> {
        match texture.inner {
            super::TextureInner::Texture { raw, .. } => {
                self.shared.context.lock().as_web_gl_texture(raw)
            }
            _ => None,
        }
    }

    /// # Safety
    ///
    /// - `name` must be a non-zero GL buffer name created respecting `desc`.
    /// - The buffer's storage size must be at least `desc.size`.
    /// - If `desc.usage` includes [`BufferUses::MAP_READ`](wgt::BufferUses::MAP_READ) or
    ///   [`BufferUses::MAP_WRITE`](wgt::BufferUses::MAP_WRITE), the GL buffer must have
    ///   been allocated with `glBufferStorage` (or equivalent) using flags compatible
    ///   with persistent mapping (`GL_MAP_PERSISTENT_BIT` plus matching read/write/coherent
    ///   bits). Buffers created with the legacy `glBufferData` family cannot be mapped
    ///   through this path.
    /// - If `drop_callback` is [`None`], wgpu-hal will take ownership of the buffer and
    ///   call `glDeleteBuffers` on it. If `drop_callback` is [`Some`], the buffer must
    ///   remain valid until the callback is invoked.
    #[cfg(any(native, Emscripten))]
    pub unsafe fn buffer_from_raw(
        &self,
        name: NonZeroU32,
        desc: &crate::BufferDescriptor,
        drop_callback: Option<crate::DropCallback>,
    ) -> super::Buffer {
        let target = if desc.usage.contains(wgt::BufferUses::INDEX) {
            glow::ELEMENT_ARRAY_BUFFER
        } else {
            glow::ARRAY_BUFFER
        };

        let is_host_visible = desc
            .usage
            .intersects(wgt::BufferUses::MAP_READ | wgt::BufferUses::MAP_WRITE);
        let is_coherent = desc
            .memory_flags
            .contains(crate::MemoryFlags::PREFER_COHERENT);

        let mut map_flags = 0;
        if desc.usage.contains(wgt::BufferUses::MAP_READ) {
            map_flags |= glow::MAP_READ_BIT;
        }
        if desc.usage.contains(wgt::BufferUses::MAP_WRITE) {
            map_flags |= glow::MAP_WRITE_BIT;
        }
        if is_host_visible {
            map_flags |= glow::MAP_PERSISTENT_BIT;
            if is_coherent {
                map_flags |= glow::MAP_COHERENT_BIT;
            }
        }
        if !is_coherent && desc.usage.contains(wgt::BufferUses::MAP_WRITE) {
            map_flags |= glow::MAP_FLUSH_EXPLICIT_BIT;
        }

        self.counters.buffers.add(1);

        super::Buffer {
            raw: Some(glow::NativeBuffer(name)),
            target,
            map_flags,
            map_state: Arc::new(Mutex::new(super::BufferMapState {
                mapped: false,
                data: None,
                offset_of_current_mapping: 0,
            })),
            drop_guard: crate::DropGuard::from_option(drop_callback).map(Arc::new),
        }
    }

    unsafe fn compile_shader(
        gl: &glow::Context,
        shader: &str,
        naga_stage: naga::ShaderStage,
        #[cfg_attr(target_family = "wasm", allow(unused))] label: Option<&str>,
    ) -> Result<(glow::Shader, naga::ShaderStage), crate::PipelineError> {
        let target = match naga_stage {
            naga::ShaderStage::Vertex => glow::VERTEX_SHADER,
            naga::ShaderStage::Fragment => glow::FRAGMENT_SHADER,
            naga::ShaderStage::Compute => glow::COMPUTE_SHADER,
            naga::ShaderStage::Task
            | naga::ShaderStage::Mesh
            | naga::ShaderStage::RayGeneration
            | naga::ShaderStage::AnyHit
            | naga::ShaderStage::ClosestHit
            | naga::ShaderStage::Miss => unreachable!(),
        };

        let raw = unsafe { gl.create_shader(target) }.unwrap();
        #[cfg(native)]
        if gl.supports_debug() {
            let name = raw.0.get();
            unsafe { gl.object_label(glow::SHADER, name, label) };
        }

        unsafe { gl.shader_source(raw, shader) };
        unsafe { gl.compile_shader(raw) };

        log::debug!("\tCompiled shader {raw:?}");

        // The status is read only when the program fails to link (see
        // `link_failure`): on the web each read waits for a round trip to
        // the GPU process.
        Ok((raw, naga_stage))
    }

    /// Why `program`, built from `shaders`, failed to link: the first shader
    /// that failed to compile, or the program's own log.
    unsafe fn link_failure(
        gl: &glow::Context,
        program: glow::Program,
        shaders: &[(glow::Shader, naga::ShaderStage)],
        has_stages: wgt::ShaderStages,
    ) -> crate::PipelineError {
        for &(shader, naga_stage) in shaders {
            if !unsafe { gl.get_shader_compile_status(shader) } {
                let msg = unsafe { gl.get_shader_info_log(shader) };
                log::error!("\tShader compilation failed: {msg}");
                return crate::PipelineError::Linkage(map_naga_stage(naga_stage), msg);
            }
        }
        crate::PipelineError::Linkage(has_stages, unsafe { gl.get_program_info_log(program) })
    }

    /// The GLSL of a stage of a program.
    fn stage_glsl<'a>(
        gl: &glow::Context,
        naga_stage: naga::ShaderStage,
        stage: &'a crate::ProgrammableStage<'a, super::ShaderModule>,
        context: CompilationContext,
    ) -> Result<Cow<'a, str>, crate::PipelineError> {
        match stage.module.source {
            super::ShaderModuleSource::Naga(ref naga) => {
                (naga.write_glsl)(gl, naga, (naga_stage, stage), context).map(Cow::Owned)
            }
            super::ShaderModuleSource::Passthrough { ref source } => Ok(Cow::Borrowed(source)),
            super::ShaderModuleSource::Templates(templates) => {
                let template = templates
                    .iter()
                    .find(|template| {
                        template.stage == naga_stage && template.entry_point == stage.entry_point
                    })
                    .ok_or(crate::PipelineError::EntryPoint(naga_stage))?;
                let stages = map_naga_stage(naga_stage);
                if context.multiview_mask.is_some()
                    || (context.force_point_size && naga_stage == naga::ShaderStage::Vertex)
                {
                    return Err(crate::PipelineError::Linkage(
                        stages,
                        "a GLSL template neither draws multiview nor writes the point size"
                            .to_owned(),
                    ));
                }
                let glsl = template
                    .expand(&|name| stage.constants.get(name).copied())
                    .map_err(|msg| crate::PipelineError::PipelineConstants(stages, msg))?;
                context.consume_template(template);
                Ok(Cow::Owned(glsl))
            }
        }
    }

    /// The GLSL naga writes for a stage of a module it holds as IR. Only a
    /// [`crate::NagaShader`] names it: the built-in shaders take GLSL
    /// templates, so a page of built-in shaders links no GLSL writer.
    pub(crate) fn naga_glsl(
        gl: &glow::Context,
        naga: &crate::NagaShader,
        (naga_stage, stage): (naga::ShaderStage, &crate::ProgrammableStage<super::ShaderModule>),
        context: CompilationContext,
    ) -> Result<String, crate::PipelineError> {
        use naga::back::glsl;
        let pipeline_options = glsl::PipelineOptions {
            shader_stage: naga_stage,
            entry_point: stage.entry_point.to_owned(),
            multiview: context
                .multiview_mask
                .map(|a| NonZeroU32::new(a.get().count_ones()).unwrap()),
        };
        let (module, info) = naga::back::pipeline_constants::process_overrides(
            &naga.module,
            &naga.info,
            Some((naga_stage, stage.entry_point)),
            stage.constants,
        )
        .map_err(|e| {
            let msg = format!("{e}");
            crate::PipelineError::PipelineConstants(map_naga_stage(naga_stage), msg)
        })?;
        let (module, info) = crate::auxil::prune::prune_decided_branches(module, info)
            .map_err(|msg| {
                crate::PipelineError::PipelineConstants(map_naga_stage(naga_stage), msg)
            })?;

        let entry_point_index = module
            .entry_points
            .iter()
            .position(|ep| ep.name.as_str() == stage.entry_point)
            .ok_or(crate::PipelineError::EntryPoint(naga_stage))?;

        use naga::proc::BoundsCheckPolicy;
        // The image bounds checks require the TEXTURE_LEVELS feature available in GL core 4.3+.
        let version = gl.version();
        let image_check = if !version.is_embedded && (version.major, version.minor) >= (4, 3) {
            BoundsCheckPolicy::ReadZeroSkipWrite
        } else {
            BoundsCheckPolicy::Unchecked
        };

        // Other bounds check are either provided by glsl or not implemented yet.
        let policies = naga::proc::BoundsCheckPolicies {
            index: BoundsCheckPolicy::Unchecked,
            buffer: BoundsCheckPolicy::Unchecked,
            image_load: image_check,
            binding_array: BoundsCheckPolicy::Unchecked,
        };

        let mut output = String::new();
        let force_point_size =
            context.force_point_size && naga_stage == naga::ShaderStage::Vertex;
        let needs_temp_options = stage.zero_initialize_workgroup_memory
            != context.layout.naga_options.zero_initialize_workgroup_memory
            || force_point_size;
        let mut temp_options;
        let naga_options = if needs_temp_options {
            // We use a conditional here, as cloning the naga_options could be expensive
            // That is, we want to avoid doing that unless we cannot avoid it
            temp_options = context.layout.naga_options.clone();
            temp_options.zero_initialize_workgroup_memory =
                stage.zero_initialize_workgroup_memory;
            temp_options
                .writer_flags
                .set(glsl::WriterFlags::FORCE_POINT_SIZE, force_point_size);
            &temp_options
        } else {
            &context.layout.naga_options
        };
        let reflection_info = glsl::write_string(
            &mut output,
            &module,
            &info,
            naga_options,
            &pipeline_options,
            policies,
        )
        .map_err(|e| {
            let msg = format!("{e}");
            crate::PipelineError::Linkage(map_naga_stage(naga_stage), msg)
        })?;

        log::debug!("Naga generated shader:\n{output}");

        context.consume_reflection(
            &module,
            info.get_entry_point(entry_point_index),
            reflection_info,
            naga_stage,
        );
        Ok(output)
    }

    /// The program of `shaders` with the slots of `layout`: the one of an
    /// earlier pipeline whose stages have the same texts and whose bindings
    /// have the same slots, or a new one. The modules cannot tell: core makes
    /// one for each pipeline of a shader it holds as IR.
    unsafe fn create_pipeline<'a>(
        &self,
        gl: &glow::Context,
        shaders: ArrayVec<ShaderStage<'a>, { crate::MAX_CONCURRENT_SHADER_STAGES }>,
        layout: &super::PipelineLayout,
        #[cfg_attr(target_family = "wasm", allow(unused))] label: Option<&str>,
        multiview_mask: Option<NonZeroU32>,
        force_point_size: bool,
    ) -> Result<Arc<super::PipelineInner>, crate::PipelineError> {
        let mut name_binding_map = NameBindingMap::default();
        let mut immediates_items = ArrayVec::<_, { crate::MAX_CONCURRENT_SHADER_STAGES }>::new();
        let mut sampler_map = [None; super::MAX_TEXTURE_SLOTS];
        let mut has_stages = wgt::ShaderStages::empty();
        let mut stages = ArrayVec::<_, { crate::MAX_CONCURRENT_SHADER_STAGES }>::new();
        let mut varyings = Vec::new();
        let mut clip_distance_count = 0;

        for &(naga_stage, stage) in &shaders {
            has_stages |= map_naga_stage(naga_stage);
            let pc_item = {
                immediates_items.push(Vec::new());
                immediates_items.last_mut().unwrap()
            };
            let context = CompilationContext {
                layout,
                sampler_map: &mut sampler_map,
                name_binding_map: &mut name_binding_map,
                immediates_items: pc_item,
                multiview_mask,
                clip_distance_count: &mut clip_distance_count,
                force_point_size,
                varyings: &mut varyings,
            };

            let glsl = Self::stage_glsl(gl, naga_stage, stage, context)?;
            stages.push((naga_stage, glsl, stage.module.label.as_deref()));
        }

        // Create empty fragment shader if only vertex shader is present
        if has_stages == wgt::ShaderStages::VERTEX {
            let glsl_version = match self.shared.shading_language_version {
                naga::back::glsl::Version::Embedded { version, .. } => format!("{version} es"),
                naga::back::glsl::Version::Desktop(version) => format!("{version}"),
            };
            log::debug!("Only vertex shader is present. Creating an empty fragment shader",);
            stages.push((
                naga::ShaderStage::Fragment,
                Cow::Owned(format!("#version {glsl_version}\n void main(void) {{}}")),
                Some("(wgpu internal) dummy fragment shader"),
            ));
        }

        let mut guard = self
            .shared
            .program_cache
            .try_lock()
            .expect("Couldn't acquire program_cache lock");
        let key = super::ProgramCacheKey {
            stages: stages
                .iter()
                .map(|(_, glsl, _)| super::StageText {
                    len: glsl.len(),
                    hash: guard.hasher().hash_one(glsl),
                })
                .collect(),
            group_to_binding_to_slot: layout
                .group_infos
                .iter()
                .map(|group| group.as_ref().map(|group| group.binding_to_slot.clone()))
                .collect(),
            sampler_map,
        };
        // This guard ensures that we can't accidentally destroy a program whilst we're about to reuse it
        // The only place that destroys a pipeline is also locking on `program_cache`
        if let Some(program) = guard.get(&key) {
            return Ok(Arc::clone(program));
        }

        let from_naga = |&(_, stage): &ShaderStage| {
            matches!(stage.module.source, super::ShaderModuleSource::Naga(_))
        };
        if let (Some(hear), [(_, vertex, _), (_, fragment, _)]) =
            (crate::OWN_PROGRAMS.get(), &stages[..])
        {
            if shaders.iter().any(from_naga) {
                hear(vertex, fragment);
            }
        }

        #[cfg(webgl)]
        let linked_ahead = self
            .shared
            .context
            .take_linked_program(stages.iter().map(|(_, glsl, _)| glsl.as_ref()));
        #[cfg(not(webgl))]
        let linked_ahead = None;
        let (program, shaders) = match linked_ahead {
            Some(program) => (program, ArrayVec::new()),
            None => unsafe { Self::link_program(gl, &stages, &varyings) }?,
        };
        let private_caps = self.shared.private_caps;
        #[cfg(native)]
        if let Some(label) = label {
            if private_caps.contains(PrivateCapabilities::DEBUG_FNS) {
                let name = program.0.get();
                unsafe { gl.object_label(glow::PROGRAM, name, Some(label)) };
            }
        }

        log::debug!("\tLinked program {program:?}");

        // Nothing is read back here: on the web each read waits for the GPU
        // process to compile and link the program, which it does one
        // program at a time. The queue reads the link at the program's
        // first use, so the caller records and submits work meanwhile.
        let program = Arc::new(super::PipelineInner {
            program,
            sampler_map,
            clip_distance_count,
            link: Mutex::new(super::ProgramLink {
                pending: Some(Box::new(PendingLink {
                    shaders,
                    has_stages,
                    name_binding_map,
                    immediates_items,
                    remap_bindings: !private_caps
                        .contains(PrivateCapabilities::SHADER_BINDING_LAYOUT),
                })),
                reader: super::LinkReader::Submission,
                linked: None,
            }),
        });
        guard.insert(key, Arc::clone(&program));
        self.shared.unread_links.fetch_add(1, Ordering::Release);
        self.shared.unreported_links.fetch_add(1, Ordering::Release);
        Ok(program)
    }

    /// Compiles `stages`, each its text and label, and links a program of
    /// them with `varyings` at their locations. The program's link is still
    /// to be read, and its shaders deleted then.
    unsafe fn link_program(
        gl: &glow::Context,
        stages: &[(naga::ShaderStage, Cow<'_, str>, Option<&str>)],
        varyings: &[(naga::ShaderStage, String, u32)],
    ) -> Result<(glow::Program, Shaders), crate::PipelineError> {
        let program = unsafe { gl.create_program() }.unwrap();
        for (naga_stage, name, location) in varyings {
            bind_varying(gl, program, *naga_stage, name, *location);
        }
        let mut shaders = Shaders::new();
        for (naga_stage, glsl, label) in stages {
            shaders.push(unsafe { Self::compile_shader(gl, glsl, *naga_stage, *label) }?);
        }
        for &(shader, _) in shaders.iter() {
            unsafe { gl.attach_shader(program, shader) };
        }
        unsafe { gl.link_program(program) };
        // WebGL keeps commands in the page's buffer until a flush or a read
        // sends them: without one the GPU process starts this link only when
        // the queue reads it.
        #[cfg(webgl)]
        unsafe {
            gl.flush()
        };
        Ok((program, shaders))
    }
}

/// The shaders of a program, each with its stage.
type Shaders = ArrayVec<(glow::Shader, naga::ShaderStage), { crate::MAX_CONCURRENT_SHADER_STAGES }>;

/// What reading a program's link needs: its shaders, kept until then for
/// the log of one that failed, and the names its uniforms are found by.
#[derive(Debug)]
pub(super) struct PendingLink {
    shaders: Shaders,
    has_stages: wgt::ShaderStages,
    name_binding_map: NameBindingMap,
    immediates_items:
        ArrayVec<Vec<naga::back::glsl::ImmediateItem>, { crate::MAX_CONCURRENT_SHADER_STAGES }>,
    /// Whether the program's bindings are set here: GLSL ES 3.00 cannot
    /// name them in the shader.
    remap_bindings: bool,
}

impl PendingLink {
    /// Reads `program`'s link and sets the bindings the shader could not
    /// name. A program that failed to link logs why and sets nothing; its
    /// draws then fail as GL fails them.
    unsafe fn finish(self, gl: &glow::Context, program: glow::Program) -> super::LinkedProgram {
        let linked_ok = unsafe { gl.get_program_link_status(program) };
        let failure = (!linked_ok).then(|| unsafe {
            super::Device::link_failure(gl, program, &self.shaders, self.has_stages)
        });
        unsafe { self.delete_shaders(gl) };
        if let Some(error) = failure {
            log::error!("A render pipeline's program did not link: {error}");
            return super::LinkedProgram::default();
        }
        if log::log_enabled!(log::Level::Debug) {
            let msg = unsafe { gl.get_program_info_log(program) };
            if !msg.is_empty() {
                log::debug!("\tLink message: {msg}");
            }
        }

        if self.remap_bindings {
            // We can't remap storage buffers this way.
            unsafe { gl.use_program(Some(program)) };
            for (ref name, (register, slot)) in self.name_binding_map {
                log::trace!("Get binding {name:?} from program {program:?}");
                match register {
                    // A link puts every uniform block on binding point 0 and
                    // every sampler on texture unit 0, so a binding at slot 0
                    // needs no call. A program's first block lookup waits for
                    // a reply from the GPU process; one whose blocks all sit
                    // at slot 0 waits for none. On WebGL in Chrome on a
                    // Huawei Mate 20 X, 7 of the 17 programs that the
                    // gauntlet's first frame reads are such programs.
                    super::BindingRegister::UniformBuffers
                    | super::BindingRegister::Textures
                    | super::BindingRegister::Images
                        if slot == 0 => {}
                    super::BindingRegister::UniformBuffers => {
                        match unsafe { gl.get_uniform_block_index(program, name) } {
                            Some(index) => {
                                log::trace!("\tBinding slot {slot} to block index {index}");
                                unsafe { gl.uniform_block_binding(program, index, slot as _) };
                            }
                            None => log::error!("No uniform block {name} in program {program:?}"),
                        }
                    }
                    super::BindingRegister::StorageBuffers => {
                        log::error!("Unable to re-map shader storage block {name}");
                    }
                    super::BindingRegister::Textures | super::BindingRegister::Images => {
                        let location = unsafe { gl.get_uniform_location(program, name) };
                        unsafe { gl.uniform_1_i32(location.as_ref(), slot as _) };
                    }
                }
            }
        }

        let mut immediates_descs = ArrayVec::new();
        for item in self.immediates_items.iter().flatten() {
            let location = unsafe { gl.get_uniform_location(program, &item.access_path) };

            log::trace!(
                "immediate data item: name={}, ty={:?}, offset={}, location={:?}",
                item.access_path,
                item.ty,
                item.offset,
                location,
            );

            if let Some(location) = location {
                immediates_descs.push(super::ImmediateDesc {
                    location,
                    offset: item.offset,
                    ty: item.ty,
                });
            }
        }

        let first_instance_location = if self.has_stages.contains(wgt::ShaderStages::VERTEX) {
            // If this returns none (the uniform isn't active), that's fine, we just won't set it.
            unsafe { gl.get_uniform_location(program, naga::back::glsl::FIRST_INSTANCE_BINDING) }
        } else {
            None
        };

        super::LinkedProgram {
            first_instance_location,
            immediates_descs,
        }
    }

    unsafe fn delete_shaders(&self, gl: &glow::Context) {
        for &(shader, _) in self.shaders.iter() {
            unsafe { gl.delete_shader(shader) };
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LinkReadMode {
    Blocking,
    NonBlocking,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LinkStatus {
    Ready,
    Linking,
    JustFinished,
}

impl super::PipelineInner {
    pub(super) fn is_linked(&self) -> bool {
        self.link.lock().pending.is_none()
    }

    /// Whether the link waits for the caller of `Device::read_program_links`.
    pub(super) fn is_deferred(&self) -> bool {
        let link = self.link.lock();
        link.pending.is_some() && link.reader == super::LinkReader::Caller
    }

    /// Attempts to read the program's link once. Under
    /// [`LinkReadMode::NonBlocking`], checks `COMPLETION_STATUS_KHR` first and
    /// returns [`LinkStatus::Linking`] without blocking if the driver is still
    /// linking in the background. When `completed` is provided, records the
    /// finished link before decrementing `unread` so `Device::read_program_links`
    /// observes it even if `unread` reaches zero.
    pub(super) unsafe fn try_read_link(
        &self,
        gl: &glow::Context,
        unread: &AtomicUsize,
        completed: Option<&AtomicUsize>,
        mode: LinkReadMode,
    ) -> LinkStatus {
        let mut link = self.link.lock();
        if link.pending.is_none() {
            return LinkStatus::Ready;
        }
        if mode == LinkReadMode::NonBlocking
            && !unsafe { gl.get_program_completion_status(self.program) }
        {
            return LinkStatus::Linking;
        }
        if let Some(pending) = link.pending.take() {
            link.linked = Some(Arc::new(unsafe { pending.finish(gl, self.program) }));
            if let Some(completed) = completed {
                completed.fetch_add(1, Ordering::Release);
            }
            unread.fetch_sub(1, Ordering::Release);
            return LinkStatus::JustFinished;
        }
        LinkStatus::Ready
    }

    /// Reads the program's link once, when a submission first uses it.
    /// `unread` counts the programs whose link no command read yet, and
    /// `completed` counts newly finished links not yet reported to
    /// `Device::read_program_links`.
    pub(super) unsafe fn read_link(
        &self,
        gl: &glow::Context,
        unread: &AtomicUsize,
        completed: &AtomicUsize,
    ) -> MutexGuard<'_, super::ProgramLink> {
        let mut link = self.link.lock();
        if let Some(pending) = link.pending.take() {
            link.linked = Some(Arc::new(unsafe { pending.finish(gl, self.program) }));
            completed.fetch_add(1, Ordering::Release);
            unread.fetch_sub(1, Ordering::Release);
        }
        link
    }

    /// What the linked program tells, read at its first use.
    pub(super) unsafe fn linked(
        &self,
        gl: &glow::Context,
        unread: &AtomicUsize,
        completed: &AtomicUsize,
    ) -> Arc<super::LinkedProgram> {
        unsafe { self.read_link(gl, unread, completed) }
            .linked
            .clone()
            .unwrap_or_default()
    }

    /// Deletes the program, with its shaders when no command used it.
    unsafe fn delete(&self, gl: &glow::Context, unread: &AtomicUsize, unreported: &AtomicUsize) {
        if let Some(pending) = self.link.lock().pending.take() {
            unread.fetch_sub(1, Ordering::Relaxed);
            unreported.fetch_sub(1, Ordering::Release);
            unsafe { pending.delete_shaders(gl) };
        }
        unsafe { gl.delete_program(self.program) };
    }
}

impl crate::Device for super::Device {
    type A = super::Api;

    unsafe fn create_buffer(
        &self,
        desc: &crate::BufferDescriptor,
    ) -> Result<(super::Buffer, wgt::BufferAddress), crate::DeviceError> {
        let target = if desc.usage.contains(wgt::BufferUses::INDEX) {
            glow::ELEMENT_ARRAY_BUFFER
        } else {
            glow::ARRAY_BUFFER
        };

        let emulate_map = self
            .shared
            .workarounds
            .contains(super::Workarounds::EMULATE_BUFFER_MAP)
            || !self
                .shared
                .private_caps
                .contains(PrivateCapabilities::BUFFER_ALLOCATION);

        if emulate_map && desc.usage.intersects(wgt::BufferUses::MAP_WRITE) {
            return Ok((
                super::Buffer {
                    raw: None,
                    target,
                    map_flags: 0,
                    map_state: Arc::new(Mutex::new(super::BufferMapState {
                        mapped: false,
                        data: Some(vec![0; desc.size as usize]),
                        offset_of_current_mapping: 0,
                    })),
                    drop_guard: None,
                },
                desc.size,
            ));
        }

        let gl = &self.shared.context.lock();

        let target = if desc.usage.contains(wgt::BufferUses::INDEX) {
            glow::ELEMENT_ARRAY_BUFFER
        } else {
            glow::ARRAY_BUFFER
        };

        let is_host_visible = desc
            .usage
            .intersects(wgt::BufferUses::MAP_READ | wgt::BufferUses::MAP_WRITE);
        let is_coherent = desc
            .memory_flags
            .contains(crate::MemoryFlags::PREFER_COHERENT);

        let mut map_flags = 0;
        if desc.usage.contains(wgt::BufferUses::MAP_READ) {
            map_flags |= glow::MAP_READ_BIT;
        }
        if desc.usage.contains(wgt::BufferUses::MAP_WRITE) {
            map_flags |= glow::MAP_WRITE_BIT;
        }

        let raw = Some(unsafe { gl.create_buffer() }.map_err(|_| crate::DeviceError::OutOfMemory)?);
        unsafe { gl.bind_buffer(target, raw) };
        let raw_size = desc
            .size
            .try_into()
            .map_err(|_| crate::DeviceError::OutOfMemory)?;

        if self
            .shared
            .private_caps
            .contains(PrivateCapabilities::BUFFER_ALLOCATION)
        {
            if is_host_visible {
                map_flags |= glow::MAP_PERSISTENT_BIT;
                if is_coherent {
                    map_flags |= glow::MAP_COHERENT_BIT;
                }
            }
            // TODO: may also be required for other calls involving `buffer_sub_data_u8_slice` (e.g. copy buffer to buffer and clear buffer)
            if desc.usage.intersects(wgt::BufferUses::QUERY_RESOLVE) {
                map_flags |= glow::DYNAMIC_STORAGE_BIT;
            }
            unsafe { gl.buffer_storage(target, raw_size, None, map_flags) };
        } else {
            assert!(!is_coherent);
            let usage = if is_host_visible {
                if desc.usage.contains(wgt::BufferUses::MAP_READ) {
                    glow::STREAM_READ
                } else {
                    glow::DYNAMIC_DRAW
                }
            } else {
                // Even if the usage doesn't contain SRC_READ, we update it internally at least once
                // Some vendors take usage very literally and STATIC_DRAW will freeze us with an empty buffer
                // https://github.com/gfx-rs/wgpu/issues/3371
                glow::DYNAMIC_DRAW
            };
            unsafe { gl.buffer_data_size(target, raw_size, usage) };
        }

        unsafe { gl.bind_buffer(target, None) };

        if !is_coherent && desc.usage.contains(wgt::BufferUses::MAP_WRITE) {
            map_flags |= glow::MAP_FLUSH_EXPLICIT_BIT;
        }
        //TODO: do we need `glow::MAP_UNSYNCHRONIZED_BIT`?

        #[cfg(native)]
        if let Some(label) = desc.label {
            if self
                .shared
                .private_caps
                .contains(PrivateCapabilities::DEBUG_FNS)
            {
                let name = raw.map_or(0, |buf| buf.0.get());
                unsafe { gl.object_label(glow::BUFFER, name, Some(label)) };
            }
        }

        let data = if emulate_map && desc.usage.contains(wgt::BufferUses::MAP_READ) {
            Some(vec![0; desc.size as usize])
        } else {
            None
        };

        self.counters.buffers.add(1);

        Ok((
            super::Buffer {
                raw,
                target,
                map_flags,
                map_state: Arc::new(Mutex::new(super::BufferMapState {
                    mapped: false,
                    data,
                    offset_of_current_mapping: 0,
                })),
                drop_guard: None,
            },
            desc.size,
        ))
    }

    unsafe fn destroy_buffer(&self, buffer: super::Buffer) {
        if buffer.drop_guard.is_none() {
            if let Some(raw) = buffer.raw {
                let gl = &self.shared.context.lock();
                unsafe { gl.delete_buffer(raw) };
            }
        }

        // For clarity, we explicitly drop the drop guard. Although this has no real semantic effect as the
        // end of the scope will drop the drop guard since this function takes ownership of the buffer.
        drop(buffer.drop_guard);

        self.counters.buffers.sub(1);
    }

    unsafe fn add_raw_buffer(&self, _buffer: &super::Buffer) {
        self.counters.buffers.add(1);
    }

    unsafe fn map_buffer(
        &self,
        buffer: &super::Buffer,
        range: crate::MemoryRange,
    ) -> Result<crate::BufferMapping, crate::DeviceError> {
        let is_coherent = buffer.map_flags & glow::MAP_COHERENT_BIT != 0;
        let ptr = match buffer.raw {
            None => {
                let mut map_state = buffer.map_state.lock();
                let vec = map_state.data.as_mut().unwrap();
                let slice = &mut vec.as_mut_slice()[range.start as usize..range.end as usize];
                slice.as_mut_ptr()
            }
            Some(raw) => {
                let gl = &self.shared.context.lock();
                unsafe { gl.bind_buffer(buffer.target, Some(raw)) };
                let mut map_state = buffer.map_state.lock();
                let ptr = if let Some(map_read_allocation) = map_state.data.as_mut() {
                    let slice = map_read_allocation.as_mut_slice();
                    unsafe { self.shared.get_buffer_sub_data(gl, buffer.target, 0, slice) };
                    slice.as_mut_ptr()
                } else {
                    map_state.offset_of_current_mapping = range.start;
                    // glMapBufferRange throws an error if length is 0.
                    // We want to allow mapping 0-sized buffer slices, so perform a workaround
                    // if the range length is 0. The resulting pointer must never be dereferenced.
                    let range_start: i32 = range
                        .start
                        .try_into()
                        .expect("Buffer range invalid for GLES");
                    let range_length: i32 = (range.end - range.start)
                        .try_into()
                        .expect("Buffer range invalid for GLES");
                    if range_length != 0 {
                        map_state.mapped = true;
                        unsafe {
                            gl.map_buffer_range(
                                buffer.target,
                                range_start,
                                range_length,
                                buffer.map_flags,
                            )
                        }
                    } else {
                        ptr::dangling_mut()
                    }
                };
                unsafe { gl.bind_buffer(buffer.target, None) };
                ptr
            }
        };
        Ok(crate::BufferMapping {
            ptr: ptr::NonNull::new(ptr).ok_or(crate::DeviceError::Lost)?,
            is_coherent,
        })
    }
    unsafe fn unmap_buffer(&self, buffer: &super::Buffer) {
        let gl = &self.shared.context.lock();
        let mut map_state = buffer.map_state.lock();
        if core::mem::replace(&mut map_state.mapped, false) {
            if let Some(raw) = buffer.raw {
                if map_state.data.is_none() {
                    unsafe { gl.bind_buffer(buffer.target, Some(raw)) };
                    unsafe { gl.unmap_buffer(buffer.target) };
                    unsafe { gl.bind_buffer(buffer.target, None) };
                    map_state.offset_of_current_mapping = 0;
                }
            }
        }
    }
    unsafe fn flush_mapped_ranges<I>(&self, buffer: &super::Buffer, ranges: I)
    where
        I: Iterator<Item = crate::MemoryRange>,
    {
        let gl = &self.shared.context.lock();
        let map_state = buffer.map_state.lock();
        if map_state.mapped {
            if let Some(raw) = buffer.raw {
                if map_state.data.is_none() {
                    unsafe { gl.bind_buffer(buffer.target, Some(raw)) };
                    for range in ranges {
                        let offset_of_current_mapping = map_state.offset_of_current_mapping;
                        unsafe {
                            gl.flush_mapped_buffer_range(
                                buffer.target,
                                (range.start - offset_of_current_mapping) as i32,
                                (range.end - range.start) as i32,
                            )
                        };
                    }
                }
            }
        }
    }
    unsafe fn invalidate_mapped_ranges<I>(&self, _buffer: &super::Buffer, _ranges: I) {
        //TODO: do we need to do anything?
    }

    unsafe fn create_texture(
        &self,
        desc: &crate::TextureDescriptor,
    ) -> Result<super::Texture, crate::DeviceError> {
        let gl = &self.shared.context.lock();

        let render_usage = wgt::TextureUses::COLOR_TARGET
            | wgt::TextureUses::DEPTH_WRITE
            | wgt::TextureUses::DEPTH_READ
            | wgt::TextureUses::STENCIL_WRITE
            | wgt::TextureUses::STENCIL_READ
            | wgt::TextureUses::TRANSIENT;
        let format_desc = self.shared.describe_texture_format(desc.format);

        let inner = if render_usage.contains(desc.usage)
            && desc.dimension == wgt::TextureDimension::D2
            && desc.size.depth_or_array_layers == 1
        {
            let raw = unsafe { gl.create_renderbuffer().unwrap() };
            unsafe { gl.bind_renderbuffer(glow::RENDERBUFFER, Some(raw)) };
            if desc.sample_count > 1 {
                unsafe {
                    gl.renderbuffer_storage_multisample(
                        glow::RENDERBUFFER,
                        desc.sample_count as i32,
                        format_desc.internal,
                        desc.size.width as i32,
                        desc.size.height as i32,
                    )
                };
            } else {
                unsafe {
                    gl.renderbuffer_storage(
                        glow::RENDERBUFFER,
                        format_desc.internal,
                        desc.size.width as i32,
                        desc.size.height as i32,
                    )
                };
            }

            #[cfg(native)]
            if let Some(label) = desc.label {
                if self
                    .shared
                    .private_caps
                    .contains(PrivateCapabilities::DEBUG_FNS)
                {
                    let name = raw.0.get();
                    unsafe { gl.object_label(glow::RENDERBUFFER, name, Some(label)) };
                }
            }

            unsafe { gl.bind_renderbuffer(glow::RENDERBUFFER, None) };
            super::TextureInner::Renderbuffer { raw }
        } else {
            let raw = unsafe { gl.create_texture().unwrap() };
            let target = super::Texture::get_info_from_desc(desc);

            unsafe { gl.bind_texture(target, Some(raw)) };
            //Note: this has to be done before defining the storage!
            match desc.format.sample_type(None, Some(self.shared.features)) {
                Some(
                    wgt::TextureSampleType::Float { filterable: false }
                    | wgt::TextureSampleType::Uint
                    | wgt::TextureSampleType::Sint,
                ) => {
                    // reset default filtering mode
                    unsafe {
                        gl.tex_parameter_i32(target, glow::TEXTURE_MIN_FILTER, glow::NEAREST as i32)
                    };
                    unsafe {
                        gl.tex_parameter_i32(target, glow::TEXTURE_MAG_FILTER, glow::NEAREST as i32)
                    };
                }
                _ => {}
            }

            if conv::is_layered_target(target) {
                unsafe {
                    if self
                        .shared
                        .private_caps
                        .contains(PrivateCapabilities::TEXTURE_STORAGE)
                    {
                        gl.tex_storage_3d(
                            target,
                            desc.mip_level_count as i32,
                            format_desc.internal,
                            desc.size.width as i32,
                            desc.size.height as i32,
                            desc.size.depth_or_array_layers as i32,
                        )
                    } else if target == glow::TEXTURE_3D {
                        let mut width = desc.size.width;
                        let mut height = desc.size.height;
                        let mut depth = desc.size.depth_or_array_layers;
                        for i in 0..desc.mip_level_count {
                            gl.tex_image_3d(
                                target,
                                i as i32,
                                format_desc.internal as i32,
                                width as i32,
                                height as i32,
                                depth as i32,
                                0,
                                format_desc.external,
                                format_desc.data_type,
                                glow::PixelUnpackData::Slice(None),
                            );
                            width = max(1, width / 2);
                            height = max(1, height / 2);
                            depth = max(1, depth / 2);
                        }
                    } else {
                        let mut width = desc.size.width;
                        let mut height = desc.size.height;
                        for i in 0..desc.mip_level_count {
                            gl.tex_image_3d(
                                target,
                                i as i32,
                                format_desc.internal as i32,
                                width as i32,
                                height as i32,
                                desc.size.depth_or_array_layers as i32,
                                0,
                                format_desc.external,
                                format_desc.data_type,
                                glow::PixelUnpackData::Slice(None),
                            );
                            width = max(1, width / 2);
                            height = max(1, height / 2);
                        }
                    }
                };
            } else if desc.sample_count > 1 {
                unsafe {
                    gl.tex_storage_2d_multisample(
                        target,
                        desc.sample_count as i32,
                        format_desc.internal,
                        desc.size.width as i32,
                        desc.size.height as i32,
                        true,
                    )
                };
            } else {
                unsafe {
                    if self
                        .shared
                        .private_caps
                        .contains(PrivateCapabilities::TEXTURE_STORAGE)
                    {
                        gl.tex_storage_2d(
                            target,
                            desc.mip_level_count as i32,
                            format_desc.internal,
                            desc.size.width as i32,
                            desc.size.height as i32,
                        )
                    } else if target == glow::TEXTURE_CUBE_MAP {
                        let mut width = desc.size.width;
                        let mut height = desc.size.height;
                        for i in 0..desc.mip_level_count {
                            for face in [
                                glow::TEXTURE_CUBE_MAP_POSITIVE_X,
                                glow::TEXTURE_CUBE_MAP_NEGATIVE_X,
                                glow::TEXTURE_CUBE_MAP_POSITIVE_Y,
                                glow::TEXTURE_CUBE_MAP_NEGATIVE_Y,
                                glow::TEXTURE_CUBE_MAP_POSITIVE_Z,
                                glow::TEXTURE_CUBE_MAP_NEGATIVE_Z,
                            ] {
                                gl.tex_image_2d(
                                    face,
                                    i as i32,
                                    format_desc.internal as i32,
                                    width as i32,
                                    height as i32,
                                    0,
                                    format_desc.external,
                                    format_desc.data_type,
                                    glow::PixelUnpackData::Slice(None),
                                );
                            }
                            width = max(1, width / 2);
                            height = max(1, height / 2);
                        }
                    } else {
                        let mut width = desc.size.width;
                        let mut height = desc.size.height;
                        for i in 0..desc.mip_level_count {
                            gl.tex_image_2d(
                                target,
                                i as i32,
                                format_desc.internal as i32,
                                width as i32,
                                height as i32,
                                0,
                                format_desc.external,
                                format_desc.data_type,
                                glow::PixelUnpackData::Slice(None),
                            );
                            width = max(1, width / 2);
                            height = max(1, height / 2);
                        }
                    }
                };
            }

            #[cfg(native)]
            if let Some(label) = desc.label {
                if self
                    .shared
                    .private_caps
                    .contains(PrivateCapabilities::DEBUG_FNS)
                {
                    let name = raw.0.get();
                    unsafe { gl.object_label(glow::TEXTURE, name, Some(label)) };
                }
            }

            unsafe { gl.bind_texture(target, None) };
            super::TextureInner::Texture { raw, target }
        };

        self.counters.textures.add(1);

        Ok(super::Texture {
            inner,
            drop_guard: None,
            mip_level_count: desc.mip_level_count,
            array_layer_count: desc.array_layer_count(),
            format: desc.format,
            format_desc,
            copy_size: desc.copy_extent(),
        })
    }

    unsafe fn destroy_texture(&self, texture: super::Texture) {
        if texture.drop_guard.is_none() {
            let gl = &self.shared.context.lock();
            match texture.inner {
                super::TextureInner::Renderbuffer { raw, .. } => {
                    unsafe { gl.delete_renderbuffer(raw) };
                }
                super::TextureInner::DefaultRenderbuffer => {}
                super::TextureInner::Texture { raw, .. } => {
                    unsafe { gl.delete_texture(raw) };
                }
                #[cfg(webgl)]
                super::TextureInner::ExternalFramebuffer { .. } => {}
                #[cfg(native)]
                super::TextureInner::ExternalNativeFramebuffer { .. } => {}
            }
        } else {
            // Externally owned: never delete the underlying GL object. On
            // WebGL an imported handle (from `texture_from_webgl_handle`)
            // additionally occupies a slot in glow's resource tracker;
            // reclaim it via `unregister_external_texture`, which does *not*
            // `gl.deleteTexture`, so the caller's handle survives.
            #[cfg(webgl)]
            if let super::TextureInner::Texture { raw, .. } = texture.inner {
                self.shared.context.lock().unregister_external_texture(raw);
            }
        }

        // For clarity, we explicitly drop the drop guard. Although this has no real semantic effect as the
        // end of the scope will drop the drop guard since this function takes ownership of the texture.
        drop(texture.drop_guard);

        self.counters.textures.sub(1);
    }

    unsafe fn add_raw_texture(&self, _texture: &super::Texture) {
        self.counters.textures.add(1);
    }

    unsafe fn create_texture_view(
        &self,
        texture: &super::Texture,
        desc: &crate::TextureViewDescriptor,
    ) -> Result<super::TextureView, crate::DeviceError> {
        self.counters.texture_views.add(1);
        Ok(super::TextureView {
            //TODO: use `super::Texture::target_for_view_dimension(desc.dimension)`?
            inner: texture.inner.clone(),
            aspects: crate::FormatAspects::new(texture.format, desc.range.aspect),
            mip_levels: desc.range.mip_range(texture.mip_level_count),
            array_layers: desc.range.layer_range(texture.array_layer_count),
            format: texture.format,
        })
    }

    unsafe fn destroy_texture_view(&self, _view: super::TextureView) {
        self.counters.texture_views.sub(1);
    }

    unsafe fn create_sampler(
        &self,
        desc: &crate::SamplerDescriptor,
    ) -> Result<super::Sampler, crate::DeviceError> {
        let gl = &self.shared.context.lock();

        let raw = unsafe { gl.create_sampler().unwrap() };

        let (min, mag) =
            conv::map_filter_modes(desc.min_filter, desc.mag_filter, desc.mipmap_filter);

        unsafe { gl.sampler_parameter_i32(raw, glow::TEXTURE_MIN_FILTER, min as i32) };
        unsafe { gl.sampler_parameter_i32(raw, glow::TEXTURE_MAG_FILTER, mag as i32) };

        unsafe {
            gl.sampler_parameter_i32(
                raw,
                glow::TEXTURE_WRAP_S,
                conv::map_address_mode(desc.address_modes[0]) as i32,
            )
        };
        unsafe {
            gl.sampler_parameter_i32(
                raw,
                glow::TEXTURE_WRAP_T,
                conv::map_address_mode(desc.address_modes[1]) as i32,
            )
        };
        unsafe {
            gl.sampler_parameter_i32(
                raw,
                glow::TEXTURE_WRAP_R,
                conv::map_address_mode(desc.address_modes[2]) as i32,
            )
        };

        if let Some(border_color) = desc.border_color {
            let border = match border_color {
                wgt::SamplerBorderColor::TransparentBlack | wgt::SamplerBorderColor::Zero => {
                    [0.0; 4]
                }
                wgt::SamplerBorderColor::OpaqueBlack => [0.0, 0.0, 0.0, 1.0],
                wgt::SamplerBorderColor::OpaqueWhite => [1.0; 4],
            };
            unsafe { gl.sampler_parameter_f32_slice(raw, glow::TEXTURE_BORDER_COLOR, &border) };
        }

        unsafe { gl.sampler_parameter_f32(raw, glow::TEXTURE_MIN_LOD, desc.lod_clamp.start) };
        unsafe { gl.sampler_parameter_f32(raw, glow::TEXTURE_MAX_LOD, desc.lod_clamp.end) };

        // If clamp is not 1, we know anisotropy is supported up to 16x
        if desc.anisotropy_clamp != 1 {
            unsafe {
                gl.sampler_parameter_f32(
                    raw,
                    glow::TEXTURE_MAX_ANISOTROPY,
                    f32::from(desc.anisotropy_clamp),
                )
            };
        }

        //set_param_float(glow::TEXTURE_LOD_BIAS, info.lod_bias.0);

        if let Some(compare) = desc.compare {
            unsafe {
                gl.sampler_parameter_i32(
                    raw,
                    glow::TEXTURE_COMPARE_MODE,
                    glow::COMPARE_REF_TO_TEXTURE as i32,
                )
            };
            unsafe {
                gl.sampler_parameter_i32(
                    raw,
                    glow::TEXTURE_COMPARE_FUNC,
                    conv::map_compare_func(compare) as i32,
                )
            };
        }

        #[cfg(native)]
        if let Some(label) = desc.label {
            if self
                .shared
                .private_caps
                .contains(PrivateCapabilities::DEBUG_FNS)
            {
                let name = raw.0.get();
                unsafe { gl.object_label(glow::SAMPLER, name, Some(label)) };
            }
        }

        self.counters.samplers.add(1);

        Ok(super::Sampler { raw })
    }

    unsafe fn destroy_sampler(&self, sampler: super::Sampler) {
        let gl = &self.shared.context.lock();
        unsafe { gl.delete_sampler(sampler.raw) };
        self.counters.samplers.sub(1);
    }

    unsafe fn create_command_encoder(
        &self,
        _desc: &crate::CommandEncoderDescriptor<super::Queue>,
    ) -> Result<super::CommandEncoder, crate::DeviceError> {
        self.counters.command_encoders.add(1);

        Ok(super::CommandEncoder {
            cmd_buffer: super::CommandBuffer::default(),
            state: Default::default(),
            private_caps: self.shared.private_caps,
            counters: Arc::clone(&self.counters),
        })
    }

    unsafe fn create_bind_group_layout(
        &self,
        desc: &crate::BindGroupLayoutDescriptor,
    ) -> Result<super::BindGroupLayout, crate::DeviceError> {
        self.counters.bind_group_layouts.add(1);
        Ok(super::BindGroupLayout {
            entries: Arc::from(desc.entries),
        })
    }

    unsafe fn destroy_bind_group_layout(&self, _bg_layout: super::BindGroupLayout) {
        self.counters.bind_group_layouts.sub(1);
    }

    unsafe fn create_pipeline_layout(
        &self,
        desc: &crate::PipelineLayoutDescriptor<super::BindGroupLayout>,
    ) -> Result<super::PipelineLayout, crate::DeviceError> {
        use naga::back::glsl;

        let mut group_infos = Vec::with_capacity(desc.bind_group_layouts.len());
        let mut num_samplers = 0u8;
        let mut num_textures = 0u8;
        let mut num_images = 0u8;
        let mut num_uniform_buffers = 0u8;
        let mut num_storage_buffers = 0u8;

        let mut writer_flags = glsl::WriterFlags::ADJUST_COORDINATE_SPACE;
        writer_flags.set(
            glsl::WriterFlags::TEXTURE_SHADOW_LOD,
            self.shared
                .private_caps
                .contains(PrivateCapabilities::SHADER_TEXTURE_SHADOW_LOD),
        );
        writer_flags.set(
            glsl::WriterFlags::DRAW_PARAMETERS,
            self.shared
                .private_caps
                .contains(PrivateCapabilities::FULLY_FEATURED_INSTANCING),
        );
        // A point list pipeline writes the point size (`create_shader`); no
        // other one does, as WebGL counts `gl_PointSize` against the 15
        // varying vectors a program may link with.
        let mut binding_map = glsl::BindingMap::default();

        for (group_index, bg_layout) in desc.bind_group_layouts.iter().enumerate() {
            let Some(bg_layout) = bg_layout else {
                group_infos.push(None);
                continue;
            };

            // create a vector with the size enough to hold all the bindings, filled with `!0`
            let mut binding_to_slot = vec![
                !0;
                bg_layout
                    .entries
                    .iter()
                    .map(|b| b.binding)
                    .max()
                    .map_or(0, |idx| idx as usize + 1)
            ]
            .into_boxed_slice();

            for entry in bg_layout.entries.iter() {
                let counter = match entry.ty {
                    wgt::BindingType::Sampler { .. } => &mut num_samplers,
                    wgt::BindingType::Texture { .. } => &mut num_textures,
                    wgt::BindingType::StorageTexture { .. } => &mut num_images,
                    wgt::BindingType::Buffer {
                        ty: wgt::BufferBindingType::Uniform,
                        ..
                    } => &mut num_uniform_buffers,
                    wgt::BindingType::Buffer {
                        ty: wgt::BufferBindingType::Storage { .. },
                        ..
                    } => &mut num_storage_buffers,
                    wgt::BindingType::AccelerationStructure { .. } => unimplemented!(),
                    wgt::BindingType::ExternalTexture => unimplemented!(),
                };

                binding_to_slot[entry.binding as usize] = *counter;
                let br = naga::ResourceBinding {
                    group: group_index as u32,
                    binding: entry.binding,
                };
                binding_map.insert(br, *counter);
                *counter += entry.count.map_or(1, |c| c.get() as u8);
            }

            group_infos.push(Some(super::BindGroupLayoutInfo {
                entries: Arc::clone(&bg_layout.entries),
                binding_to_slot,
            }));
        }

        self.counters.pipeline_layouts.add(1);

        Ok(super::PipelineLayout {
            group_infos: group_infos.into_boxed_slice(),
            naga_options: glsl::Options {
                version: self.shared.shading_language_version,
                writer_flags,
                binding_map,
                zero_initialize_workgroup_memory: true,
            },
        })
    }

    unsafe fn destroy_pipeline_layout(&self, _pipeline_layout: super::PipelineLayout) {
        self.counters.pipeline_layouts.sub(1);
    }

    unsafe fn create_bind_group(
        &self,
        desc: &crate::BindGroupDescriptor<
            super::BindGroupLayout,
            super::Buffer,
            super::Sampler,
            super::TextureView,
            super::AccelerationStructure,
        >,
    ) -> Result<super::BindGroup, crate::DeviceError> {
        let mut contents = Vec::new();

        let layout_and_entry_iter = desc.entries.iter().map(|entry| {
            let layout = desc
                .layout
                .entries
                .iter()
                .find(|layout_entry| layout_entry.binding == entry.binding)
                .expect("internal error: no layout entry found with binding slot");
            (entry, layout)
        });
        for (entry, layout) in layout_and_entry_iter {
            let binding = match layout.ty {
                wgt::BindingType::Buffer { .. } => {
                    let bb = &desc.buffers[entry.resource_index as usize];
                    super::RawBinding::Buffer {
                        raw: bb.buffer.raw.unwrap(),
                        offset: bb.offset as i32,
                        size: bb.size.get() as i32,
                    }
                }
                wgt::BindingType::Sampler { .. } => {
                    let sampler = desc.samplers[entry.resource_index as usize];
                    super::RawBinding::Sampler(sampler.raw)
                }
                wgt::BindingType::Texture { view_dimension, .. } => {
                    let view = desc.textures[entry.resource_index as usize].view;
                    if view.array_layers.start != 0 {
                        log::error!("Unable to create a sampled texture binding for non-zero array layer.\n{}",
                            "This is an implementation problem of wgpu-hal/gles backend.")
                    }
                    let (raw, target) = view.inner.as_native();

                    // GLES adapters should always have a valid binding view dimension specified,
                    // validated at the core layer.
                    debug_assert_eq!(
                        target,
                        super::Texture::target_for_view_dimension(view_dimension)
                    );

                    super::RawBinding::Texture {
                        raw,
                        target,
                        aspects: view.aspects,
                        mip_levels: view.mip_levels.clone(),
                    }
                }
                wgt::BindingType::StorageTexture {
                    access,
                    format,
                    view_dimension,
                } => {
                    let view = desc.textures[entry.resource_index as usize].view;
                    let format_desc = self.shared.describe_texture_format(format);
                    let (raw, _target) = view.inner.as_native();
                    super::RawBinding::Image(super::ImageBinding {
                        raw,
                        mip_level: view.mip_levels.start,
                        array_layer: match view_dimension {
                            wgt::TextureViewDimension::D2Array
                            | wgt::TextureViewDimension::CubeArray => None,
                            _ => Some(view.array_layers.start),
                        },
                        access: conv::map_storage_access(access),
                        format: format_desc.internal,
                    })
                }
                wgt::BindingType::AccelerationStructure { .. } => unimplemented!(),
                wgt::BindingType::ExternalTexture => unimplemented!(),
            };
            contents.push(binding);
        }

        self.counters.bind_groups.add(1);

        Ok(super::BindGroup {
            contents: contents.into_boxed_slice(),
        })
    }

    unsafe fn destroy_bind_group(&self, _group: super::BindGroup) {
        self.counters.bind_groups.sub(1);
    }

    unsafe fn create_shader_module(
        &self,
        desc: &crate::ShaderModuleDescriptor,
        shader: crate::ShaderInput,
    ) -> Result<super::ShaderModule, crate::ShaderError> {
        self.counters.shader_modules.add(1);

        Ok(super::ShaderModule {
            source: match shader {
                crate::ShaderInput::Naga(naga) => super::ShaderModuleSource::Naga(naga),
                // The backend doesn't yet expose this feature so it should be fine
                crate::ShaderInput::Glsl { shader, .. } => super::ShaderModuleSource::Passthrough {
                    source: shader.to_owned(),
                },
                crate::ShaderInput::GlslTemplates(templates) => {
                    super::ShaderModuleSource::Templates(templates)
                }
                crate::ShaderInput::SpirV(_)
                | crate::ShaderInput::MetalLib { .. }
                | crate::ShaderInput::Msl { .. }
                | crate::ShaderInput::Dxil { .. }
                | crate::ShaderInput::Hlsl { .. } => {
                    unreachable!()
                }
            },
            label: desc.label.map(|str| str.to_string()),
        })
    }

    unsafe fn destroy_shader_module(&self, _module: super::ShaderModule) {
        self.counters.shader_modules.sub(1);
    }

    unsafe fn create_render_pipeline(
        &self,
        desc: &crate::RenderPipelineDescriptor<
            super::PipelineLayout,
            super::ShaderModule,
            super::PipelineCache,
        >,
    ) -> Result<super::RenderPipeline, crate::PipelineError> {
        let (vertex_stage, vertex_buffers) = match &desc.vertex_processor {
            crate::VertexProcessor::Standard {
                vertex_buffers,
                ref vertex_stage,
            } => (vertex_stage, vertex_buffers),
            crate::VertexProcessor::Mesh { .. } => unreachable!(),
        };
        let gl = &self.shared.context.lock();
        let mut shaders = ArrayVec::new();
        shaders.push((naga::ShaderStage::Vertex, vertex_stage));
        if let Some(ref fs) = desc.fragment_stage {
            shaders.push((naga::ShaderStage::Fragment, fs));
        }
        let points = desc.primitive.topology == wgt::PrimitiveTopology::PointList;
        let inner = unsafe {
            self.create_pipeline(
                gl,
                shaders,
                desc.layout,
                desc.label,
                desc.multiview_mask,
                points,
            )
        }?;

        let (vertex_buffers, vertex_attributes) = {
            let mut buffers = Vec::new();
            let mut attributes = Vec::new();
            for (index, vb_layout) in vertex_buffers.iter().enumerate() {
                let vb_desc = if let Some(vb_layout) = vb_layout {
                    for vat in vb_layout.attributes.iter() {
                        let format_desc = conv::describe_vertex_format(vat.format);
                        attributes.push(super::AttributeDesc {
                            location: vat.shader_location,
                            offset: vat.offset as u32,
                            buffer_index: index as u32,
                            format_desc,
                        });
                    }
                    Some(super::VertexBufferDesc {
                        step: vb_layout.step_mode,
                        stride: vb_layout.array_stride as u32,
                    })
                } else {
                    None
                };
                buffers.push(vb_desc);
            }
            (buffers.into_boxed_slice(), attributes.into_boxed_slice())
        };

        let color_targets = {
            let mut targets = Vec::new();
            for ct in desc.color_targets.iter().filter_map(|at| at.as_ref()) {
                targets.push(super::ColorTargetDesc {
                    mask: ct.write_mask,
                    blend: ct.blend.as_ref().map(conv::map_blend),
                });
            }
            //Note: if any of the states are different, and `INDEPENDENT_BLEND` flag
            // is not exposed, then this pipeline will not bind correctly.
            targets.into_boxed_slice()
        };

        self.counters.render_pipelines.add(1);

        Ok(super::RenderPipeline {
            inner,
            primitive: desc.primitive,
            vertex_buffers,
            vertex_attributes,
            color_targets,
            depth: desc.depth_stencil.as_ref().map(|ds| super::DepthState {
                function: conv::map_compare_func(ds.depth_compare.unwrap_or_default()),
                mask: ds.depth_write_enabled.unwrap_or_default(),
            }),
            depth_bias: desc
                .depth_stencil
                .as_ref()
                .map(|ds| ds.bias)
                .unwrap_or_default(),
            stencil: desc
                .depth_stencil
                .as_ref()
                .map(|ds| conv::map_stencil(&ds.stencil)),
            alpha_to_coverage_enabled: desc.multisample.alpha_to_coverage_enabled,
        })
    }

    unsafe fn destroy_render_pipeline(&self, pipeline: super::RenderPipeline) {
        // If the pipeline only has 2 strong references remaining, they're `pipeline` and `program_cache`
        // This is safe to assume as long as:
        // - `RenderPipeline` can't be cloned
        // - The only place that we can get a new reference is during `program_cache.lock()`
        if Arc::strong_count(&pipeline.inner) == 2 {
            let gl = &self.shared.context.lock();
            let mut program_cache = self.shared.program_cache.lock();
            program_cache.retain(|_, program| program.program != pipeline.inner.program);
            unsafe {
                pipeline
                    .inner
                    .delete(gl, &self.shared.unread_links, &self.shared.unreported_links)
            };
        }

        self.counters.render_pipelines.sub(1);
    }

    unsafe fn create_compute_pipeline(
        &self,
        desc: &crate::ComputePipelineDescriptor<
            super::PipelineLayout,
            super::ShaderModule,
            super::PipelineCache,
        >,
    ) -> Result<super::ComputePipeline, crate::PipelineError> {
        let gl = &self.shared.context.lock();
        let mut shaders = ArrayVec::new();
        shaders.push((naga::ShaderStage::Compute, &desc.stage));
        let inner =
            unsafe { self.create_pipeline(gl, shaders, desc.layout, desc.label, None, false) }?;

        self.counters.compute_pipelines.add(1);

        Ok(super::ComputePipeline { inner })
    }

    unsafe fn destroy_compute_pipeline(&self, pipeline: super::ComputePipeline) {
        // If the pipeline only has 2 strong references remaining, they're `pipeline` and `program_cache``
        // This is safe to assume as long as:
        // - `ComputePipeline` can't be cloned
        // - The only place that we can get a new reference is during `program_cache.lock()`
        if Arc::strong_count(&pipeline.inner) == 2 {
            let gl = &self.shared.context.lock();
            let mut program_cache = self.shared.program_cache.lock();
            program_cache.retain(|_, program| program.program != pipeline.inner.program);
            unsafe {
                pipeline
                    .inner
                    .delete(gl, &self.shared.unread_links, &self.shared.unreported_links)
            };
        }

        self.counters.compute_pipelines.sub(1);
    }

    unsafe fn create_ray_tracing_pipeline(
        &self,
        _desc: &crate::RayTracingPipelineDescriptor<
            super::PipelineLayout,
            super::ShaderModule,
            super::PipelineCache,
        >,
    ) -> Result<super::RayTracingPipeline, crate::PipelineError> {
        unimplemented!("Ray tracing is unsupported on GL")
    }

    unsafe fn destroy_ray_tracing_pipeline(&self, _pipeline: super::RayTracingPipeline) {
        unimplemented!("Ray tracing is unsupported on GL")
    }

    unsafe fn get_raytracing_pipeline_group_data(
        &self,
        _pipeline: &super::RayTracingPipeline,
        _groups: core::ops::Range<u32>,
    ) -> Result<Vec<u8>, crate::DeviceError> {
        unimplemented!("Ray tracing is unsupported on GL")
    }

    unsafe fn create_pipeline_cache(
        &self,
        _: &crate::PipelineCacheDescriptor<'_>,
    ) -> Result<super::PipelineCache, crate::PipelineCacheError> {
        // Even though the cache doesn't do anything, we still return something here
        // as the least bad option
        Ok(super::PipelineCache)
    }
    unsafe fn destroy_pipeline_cache(&self, _: super::PipelineCache) {}

    #[cfg_attr(target_family = "wasm", allow(unused))]
    unsafe fn create_query_set(
        &self,
        desc: &wgt::QuerySetDescriptor<crate::Label>,
    ) -> Result<super::QuerySet, crate::DeviceError> {
        let gl = &self.shared.context.lock();

        let mut queries = Vec::with_capacity(desc.count as usize);
        for _ in 0..desc.count {
            let query =
                unsafe { gl.create_query() }.map_err(|_| crate::DeviceError::OutOfMemory)?;

            // We aren't really able to, in general, label queries.
            //
            // We could take a timestamp here to "initialize" the query,
            // but that's a bit of a hack, and we don't want to insert
            // random timestamps into the command stream of we don't have to.

            queries.push(query);
        }

        self.counters.query_sets.add(1);

        Ok(super::QuerySet {
            queries: queries.into_boxed_slice(),
            target: match desc.ty {
                wgt::QueryType::Occlusion => glow::ANY_SAMPLES_PASSED_CONSERVATIVE,
                wgt::QueryType::Timestamp => glow::TIMESTAMP,
                _ => unimplemented!(),
            },
        })
    }

    unsafe fn destroy_query_set(&self, set: super::QuerySet) {
        let gl = &self.shared.context.lock();
        for &query in set.queries.iter() {
            unsafe { gl.delete_query(query) };
        }
        self.counters.query_sets.sub(1);
    }

    unsafe fn create_fence(&self) -> Result<super::Fence, crate::DeviceError> {
        self.counters.fences.add(1);
        Ok(super::Fence::new(&self.shared.options))
    }

    unsafe fn destroy_fence(&self, fence: super::Fence) {
        let gl = &self.shared.context.lock();
        fence.destroy(gl);
        self.counters.fences.sub(1);
    }

    unsafe fn get_fence_value(
        &self,
        fence: &super::Fence,
    ) -> Result<crate::FenceValue, crate::DeviceError> {
        #[cfg_attr(target_family = "wasm", allow(clippy::needless_borrow))]
        Ok(fence.get_latest(&self.shared.context.lock()))
    }
    unsafe fn wait(
        &self,
        fence: &super::Fence,
        wait_value: crate::FenceValue,
        timeout: Option<core::time::Duration>,
    ) -> Result<bool, crate::DeviceError> {
        if fence.satisfied(wait_value) {
            return Ok(true);
        }

        let gl = &self.shared.context.lock();
        // MAX_CLIENT_WAIT_TIMEOUT_WEBGL is:
        // - 1s in Gecko https://searchfox.org/mozilla-central/rev/754074e05178e017ef6c3d8e30428ffa8f1b794d/dom/canvas/WebGLTypes.h#1386
        // - 0 in WebKit https://github.com/WebKit/WebKit/blob/4ef90d4672ca50267c0971b85db403d9684508ea/Source/WebCore/html/canvas/WebGL2RenderingContext.cpp#L110
        // - 0 in Chromium https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/modules/webgl/webgl2_rendering_context_base.cc;l=112;drc=a3cb0ac4c71ec04abfeaed199e5d63230eca2551
        let timeout_ns = if cfg!(any(webgl, Emscripten)) {
            0
        } else {
            timeout
                .map(|t| t.as_nanos().min(u32::MAX as u128) as u32)
                .unwrap_or(u32::MAX)
        };
        fence.wait(gl, wait_value, timeout_ns)
    }

    unsafe fn start_graphics_debugger_capture(&self) -> bool {
        #[cfg(all(native, feature = "renderdoc"))]
        return unsafe {
            self.render_doc
                .start_frame_capture(self.shared.context.raw_context(), ptr::null_mut())
        };
        #[allow(unreachable_code)]
        false
    }
    unsafe fn stop_graphics_debugger_capture(&self) {
        #[cfg(all(native, feature = "renderdoc"))]
        unsafe {
            self.render_doc
                .end_frame_capture(ptr::null_mut(), ptr::null_mut())
        }
    }
    unsafe fn create_acceleration_structure(
        &self,
        _desc: &crate::AccelerationStructureDescriptor,
    ) -> Result<super::AccelerationStructure, crate::DeviceError> {
        unimplemented!()
    }
    unsafe fn get_acceleration_structure_build_sizes<'a>(
        &self,
        _desc: &crate::GetAccelerationStructureBuildSizesDescriptor<'a, super::Buffer>,
    ) -> crate::AccelerationStructureBuildSizes {
        unimplemented!()
    }
    unsafe fn get_acceleration_structure_device_address(
        &self,
        _acceleration_structure: &super::AccelerationStructure,
    ) -> wgt::BufferAddress {
        unimplemented!()
    }
    unsafe fn destroy_acceleration_structure(
        &self,
        _acceleration_structure: super::AccelerationStructure,
    ) {
    }

    fn tlas_instance_to_bytes(&self, _instance: TlasInstance, _to_extend: &mut Vec<u8>) {
        unimplemented!()
    }

    fn get_internal_counters(&self) -> wgt::HalCounters {
        self.counters.as_ref().clone()
    }

    fn check_if_oom(&self) -> Result<(), crate::DeviceError> {
        Ok(())
    }
}

#[cfg(send_sync)]
unsafe impl Sync for super::Device {}
#[cfg(send_sync)]
unsafe impl Send for super::Device {}
