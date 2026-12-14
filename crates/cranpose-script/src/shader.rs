use cranpose_ui_graphics::{RenderEffect, RuntimeShader};

use crate::error::ScriptError;

/// Opaque session-scoped handle referring to a host-registered dynamic shader.
///
/// Scripts hold only opaque handles and never pass raw GPU bytecode or
/// unverified shader programs directly to the renderer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct DynamicShaderHandle(pub u64);

/// Maximum number of `f32` user uniforms accepted per dynamic shader binding
/// (`64 * 4 = 256` bytes, matching the compositor backdrop uniform cap).
pub const MAX_SCRIPT_SHADER_UNIFORM_FLOATS: usize = 64;

#[derive(Clone, Debug)]
struct RegisteredShader {
    handle: DynamicShaderHandle,
    name: String,
    template: RuntimeShader,
}

/// Session-scoped registry of dynamic shaders accessible to live scripts via
/// opaque [`DynamicShaderHandle`] values.
#[derive(Clone, Debug, Default)]
pub struct ShaderRegistry {
    next_id: u64,
    entries: Vec<RegisteredShader>,
}

impl ShaderRegistry {
    /// Creates an empty shader registry.
    pub const fn new() -> Self {
        Self {
            next_id: 1,
            entries: Vec::new(),
        }
    }

    /// Registers `shader` under `name`, returning a fresh opaque handle.
    ///
    /// Re-registering an existing `name` replaces its template in place and
    /// preserves its handle so running scripts pick up the updated shader.
    pub fn register(
        &mut self,
        name: impl Into<String>,
        shader: RuntimeShader,
    ) -> DynamicShaderHandle {
        let name = name.into();
        if let Some(slot) = self.entries.iter_mut().find(|entry| entry.name == name) {
            slot.template = shader;
            return slot.handle;
        }
        let handle = DynamicShaderHandle(self.next_id);
        self.next_id = self.next_id.saturating_add(1);
        self.entries.push(RegisteredShader {
            handle,
            name,
            template: shader,
        });
        handle
    }

    /// Resolves a registered shader by its script-visible name.
    pub fn resolve_name(&self, name: &str) -> Option<DynamicShaderHandle> {
        self.entries
            .iter()
            .find(|entry| entry.name == name)
            .map(|entry| entry.handle)
    }

    /// Returns the content source hash of the shader registered under `handle`.
    pub fn shader_source_hash(&self, handle: DynamicShaderHandle) -> Option<u64> {
        self.entries
            .iter()
            .find(|entry| entry.handle == handle)
            .map(|entry| entry.template.source_hash())
    }

    /// Returns the number of registered dynamic shaders in this registry.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns `true` when no dynamic shaders are registered.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Removes a dynamic shader by handle, returning `true` if it existed.
    pub fn remove(&mut self, handle: DynamicShaderHandle) -> bool {
        let Some(index) = self.entries.iter().position(|entry| entry.handle == handle) else {
            return false;
        };
        self.entries.swap_remove(index);
        true
    }

    /// Instantiates a [`RenderEffect`] from `handle`, applying `uniforms` and an
    /// optional outward `input_padding` in logical pixels.
    pub fn instantiate_effect(
        &self,
        handle: DynamicShaderHandle,
        uniforms: &[f32],
        input_padding: Option<f32>,
    ) -> Result<RenderEffect, ScriptError> {
        if uniforms.len() > MAX_SCRIPT_SHADER_UNIFORM_FLOATS {
            return Err(ScriptError::InvalidShaderUniforms(format!(
                "{} floats exceeds script limit {}",
                uniforms.len(),
                MAX_SCRIPT_SHADER_UNIFORM_FLOATS
            )));
        }
        let Some(entry) = self.entries.iter().find(|entry| entry.handle == handle) else {
            return Err(ScriptError::ShaderNotFound(format!("handle:{}", handle.0)));
        };
        let mut shader = entry.template.clone();
        for (index, &value) in uniforms.iter().enumerate() {
            if !value.is_finite() {
                return Err(ScriptError::InvalidShaderUniforms(format!(
                    "uniform[{index}] must be finite"
                )));
            }
            shader
                .try_set_float(index, value)
                .map_err(|err| ScriptError::InvalidShaderUniforms(err.to_string()))?;
        }
        if let Some(padding) = input_padding {
            if !padding.is_finite() || padding < 0.0 {
                return Err(ScriptError::InvalidShaderUniforms(
                    "input padding must be finite and non-negative".to_string(),
                ));
            }
            shader.set_input_padding(padding);
        }
        Ok(RenderEffect::runtime_shader(shader))
    }
}
