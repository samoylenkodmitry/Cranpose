// The shaders that an app writes, in a page.
//
// Such a shader needs naga: the renderer checks it, and a WebGL device takes
// it as the GLSL that naga writes. That is more than a megabyte of a page, so
// it is linked only by the calls here. Everything through which an app hands
// its WGSL to the framework calls `enable_app_wgsl`; the framework's own
// shaders come with their GLSL (`FrameworkShader`) and never do.

// Links naga into a page. Nothing on other platforms, which always have it.
#[inline]
pub(crate) fn enable_app_wgsl() {
    #[cfg(all(target_arch = "wasm32", feature = "web-gpu-shaders"))]
    {
        wgpu::enable_wgsl_on_gl();
        cranpose_shader_passes::enable_app_shaders();
    }
}
