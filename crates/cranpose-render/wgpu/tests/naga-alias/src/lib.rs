// Builds only if the module of the `naga` alias is the one that the wgpu fork
// takes, which a `[patch]` of upstream naga cannot give a dependant.

use std::borrow::Cow;

pub fn shader_source(module: naga::Module) -> wgpu::ShaderSource<'static> {
    wgpu::ShaderSource::Naga(Cow::Owned(module))
}
