//! A runtime shader of the framework, with the GLSL that the build wrote of it.

use std::sync::{Arc, OnceLock};

use crate::{
    framework_shaders::runtime_module_identity, runtime_shader_registry::RuntimeGlslTemplate,
};

/// The WGSL of a runtime shader that the framework ships.
///
/// [`RuntimeShader::of_framework`](crate::RuntimeShader::of_framework) makes a
/// shader of it. In a page that a WebGL device may draw, the value also holds
/// the shader's GLSL templates. A page therefore needs no `naga` for the
/// framework's own effects. Each value is a `static`: its source is shared by
/// all the shaders made of it.
pub struct FrameworkShader {
    wgsl: &'static str,
    source_hash: u64,
    source: OnceLock<Arc<str>>,
    // the name of the module and its templates
    #[cfg(all(target_arch = "wasm32", feature = "web-gpu-shaders"))]
    glsl: (&'static str, &'static [RuntimeGlslTemplate]),
}

impl FrameworkShader {
    /// The module `name` of
    /// [`RUNTIME_MODULES`](crate::framework_shaders::RUNTIME_MODULES), whose
    /// text is `wgsl`. `templates` are its GLSL templates in a page, and
    /// nothing elsewhere.
    pub const fn new(
        name: &'static str,
        wgsl: &'static str,
        templates: &'static [RuntimeGlslTemplate],
    ) -> Self {
        assert!(
            !templates.is_empty()
                || !cfg!(all(target_arch = "wasm32", feature = "web-gpu-shaders")),
            "a framework shader in a page needs its GLSL templates"
        );
        let (source_hash, len) = runtime_module_identity(name);
        assert!(len == wgsl.len(), "the name of another module");
        Self {
            wgsl,
            source_hash,
            source: OnceLock::new(),
            #[cfg(all(target_arch = "wasm32", feature = "web-gpu-shaders"))]
            glsl: (name, templates),
        }
    }

    /// Tells the renderer of this page about the shader before one is made: a
    /// recorded pipeline of it then builds ahead of its first draw.
    #[inline]
    pub fn register(&self) {
        #[cfg(target_arch = "wasm32")]
        self.source();
    }

    // The text that all shaders of this source share, and its hash.
    pub(crate) fn source(&self) -> (&Arc<str>, u64) {
        let source = self.source.get_or_init(|| {
            #[cfg(target_arch = "wasm32")]
            self.publish();
            Arc::from(self.wgsl)
        });
        (source, self.source_hash)
    }

    #[cfg(target_arch = "wasm32")]
    fn publish(&self) {
        use crate::runtime_shader_registry as registry;
        #[cfg(feature = "web-gpu-shaders")]
        registry::register_runtime_gl_templates(
            self.glsl.0,
            self.source_hash,
            self.wgsl.len(),
            self.glsl.1,
        );
        registry::register_runtime_shader_source(self.wgsl);
    }
}
