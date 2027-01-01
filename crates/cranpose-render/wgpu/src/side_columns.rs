use cranpose_ui_graphics::SliceSide;

const NEAR_SIDE: [wgpu::VertexAttribute; 1] = wgpu::vertex_attr_array![0 => Uint32x4];
const FAR_SIDE: [wgpu::VertexAttribute; 1] = wgpu::vertex_attr_array![1 => Uint32x4];

// The sides of path fills, bound twice: from a slice's first side and from
// the next one.
pub(crate) fn side_vertex_layouts() -> [wgpu::VertexBufferLayout<'static>; 2] {
    let layout = |attributes| wgpu::VertexBufferLayout {
        array_stride: size_of::<SliceSide>() as u64,
        step_mode: wgpu::VertexStepMode::Instance,
        attributes,
    };
    [layout(&NEAR_SIDE), layout(&FAR_SIDE)]
}
