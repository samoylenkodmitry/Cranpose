//! Shaders written as WGSL, or given as naga's IR, on a WebGL device.
//!
//! WebGL compiles GLSL alone, so naga has to parse such a shader, check it and
//! write its GLSL. That is a large part of a page's WebAssembly, and a page
//! whose shaders are all GLSL templates needs none of it. So nothing but
//! [`enable_wgsl_on_gl`] names that code here: a page that never calls it does
//! not link the code.

use alloc::{string::ToString as _, sync::Arc};

use wgpu_sync::OnceRef;
use wgt::error::{ErrorType, WebGpuError};

use super::Device;
use crate::{
    pipeline::{ShaderModule, ShaderModuleDescriptor, ShaderModuleSource},
    LabelHelpers as _,
};

type CreateShaderModule = for<'a> fn(
    &Arc<Device>,
    &ShaderModuleDescriptor<'a>,
    ShaderModuleSource<'a>,
) -> Arc<ShaderModule>;

static CREATE_SHADER_MODULE: OnceRef<'static, CreateShaderModule> = OnceRef::new();

/// Lets the WebGL devices of this page take shaders written as WGSL. A second
/// call does nothing. No device has to exist yet.
pub fn enable_wgsl_on_gl() {
    static FROM_SOURCE: CreateShaderModule = Device::create_shader_module_from_source;
    // A slot that is already full holds the same function.
    let _ = CREATE_SHADER_MODULE.set(&FROM_SOURCE);
}

#[macro_rules_attribute::apply(error_debug!)]
#[derive(Clone, thiserror::Error)]
#[error("a WebGL device takes shaders written as WGSL only after `wgpu::enable_wgsl_on_gl()`")]
struct WgslOnGlDisabled;

impl WebGpuError for WgslOnGlDisabled {
    fn webgpu_error_type(&self) -> ErrorType {
        ErrorType::Validation
    }
}

pub(super) fn create_shader_module<'a>(
    device: &Arc<Device>,
    desc: &ShaderModuleDescriptor<'a>,
    source: ShaderModuleSource<'a>,
) -> Arc<ShaderModule> {
    if let Some(create) = CREATE_SHADER_MODULE.get() {
        return create(device, desc, source);
    }
    let module = ShaderModule::invalid(
        Arc::clone(device),
        desc.label.to_string(),
        wgt::CompilationInfo {
            messages: alloc::vec![wgt::CompilationMessage {
                message: WgslOnGlDisabled.to_string(),
                message_type: wgt::CompilationMessageType::Error,
                location: None,
            }],
        },
    );
    device.handle_error(
        WgslOnGlDisabled,
        desc.label.as_deref(),
        "Device::create_shader_module",
    );
    module
}
