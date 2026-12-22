// One rectangle of a cleared pass, in clip space, in the colour of the clear.

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) rgba: vec4<f32>,
};

@vertex
fn vs_main(
    @builtin(vertex_index) vertex_index: u32,
    @location(0) ndc: vec4<f32>,
    @location(1) rgba: vec4<f32>,
) -> VsOut {
    let x = select(ndc.x, ndc.z, (vertex_index & 1u) != 0u);
    let y = select(ndc.y, ndc.w, (vertex_index & 2u) != 0u);
    return VsOut(vec4<f32>(x, y, 0.0, 1.0), rgba);
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    return in.rgba;
}
