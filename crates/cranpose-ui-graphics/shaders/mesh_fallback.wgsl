// Triangles of position and premultiplied colour, which the CPU laid out.

struct Vertex {
    @location(0) position: vec3<f32>,
    @location(1) color: vec4<f32>,
}

struct Shaded {
    @builtin(position) position: vec4<f32>,
    @location(0) color: vec4<f32>,
}

@vertex
fn vs_mesh(vertex: Vertex) -> Shaded {
    return Shaded(vec4<f32>(vertex.position, 1.0), vertex.color);
}

@fragment
fn fs_mesh(shaded: Shaded) -> @location(0) vec4<f32> {
    return shaded.color;
}
