// Browser WebGPU (Dawn -> Mesa ANV) and WebGL2 (ANGLE -> Mesa ANV) on Linux
// Intel Gen12 hit the same FCV_CCS_E fast-clear stale-backing-pixel bug as
// native Vulkan (`pass.rs`), without a Vulkan HAL hook for
// `vkCmdClearAttachments`. This path shares `collect_pre_clear_rects` and
// pre-fills those un-occluded blended rects with one unblended (`blend: None`)
// instanced draw per cleared pass using the shared per-frame vertex ring.

use smallvec::SmallVec;

use super::{
    rects::{MAX_PRE_CLEAR_RECTS, collect_pre_clear_rects},
    spec::PreClearPass,
};
use crate::{
    GpuTarget,
    draw_pass::{PassSegments, TrackedPass},
    frame_graph::{BufferUpload, FrameCommandRecorder, UploadAllocatorSpec},
    render::PassDepth,
};

const PRE_CLEAR_WGSL: &str = "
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
";

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct PreClearInstance {
    ndc: [f32; 4],
    rgba: [f32; 4],
}

impl PreClearInstance {
    const ATTRS: [wgpu::VertexAttribute; 2] =
        wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4];

    fn layout() -> wgpu::VertexBufferLayout<'static> {
        wgpu::VertexBufferLayout {
            array_stride: size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &Self::ATTRS,
        }
    }

    fn from_rect([x, y, w, h]: [u32; 4], (target_w, target_h): (u32, u32), rgba: [f32; 4]) -> Self {
        let inv_w = 2.0 / target_w as f32;
        let inv_h = 2.0 / target_h as f32;
        let x0 = x as f32 * inv_w - 1.0;
        let x1 = (x + w) as f32 * inv_w - 1.0;
        let y0 = 1.0 - y as f32 * inv_h;
        let y1 = 1.0 - (y + h) as f32 * inv_h;
        Self {
            ndc: [x0, y0, x1, y1],
            rgba,
        }
    }

    fn full_target(rgba: [f32; 4]) -> Self {
        Self {
            ndc: [-1.0, 1.0, 1.0, -1.0],
            rgba,
        }
    }
}

pub(crate) enum PreClearToken {
    Empty,
    Fill {
        depth: PassDepth,
        instances: BufferUpload,
        count: u32,
    },
}

struct WebPreClearResources {
    pipelines: [wgpu::RenderPipeline; 2],
}

impl WebPreClearResources {
    fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ANV Pre-Clear Pipeline Layout"),
            bind_group_layouts: &[],
            immediate_size: 0,
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ANV Pre-Clear Shader"),
            source: wgpu::ShaderSource::Wgsl(PRE_CLEAR_WGSL.into()),
        });
        let buffers = [Some(PreClearInstance::layout())];
        let build = |depth: PassDepth| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("ANV Pre-Clear Pipeline"),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    buffers: &buffers,
                    compilation_options: Default::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs_main"),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: Default::default(),
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleStrip,
                    ..Default::default()
                },
                depth_stencil: depth.overlay_state(),
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        Self {
            pipelines: [build(PassDepth::Off), build(PassDepth::On)],
        }
    }

    // Out of line: only a device with the bug fills.
    #[inline(never)]
    fn fill_blended<C: FrameCommandRecorder>(
        &self,
        device: &wgpu::Device,
        recorder: &mut C,
        segments: PassSegments<'_>,
        pass: PreClearPass<'_>,
        load_op: &mut wgpu::LoadOp<wgpu::Color>,
    ) -> PreClearToken {
        // Never replace LoadOp::Clear before the pre-clear pipeline has landed.
        if !self.pipelines[pass.depth.index()].is_ready() {
            return PreClearToken::Empty;
        }
        let wgpu::LoadOp::Clear(color) = *load_op else {
            return PreClearToken::Empty;
        };
        let target_size = (pass.target.width, pass.target.height);
        if target_size.0 == 0 || target_size.1 == 0 {
            return PreClearToken::Empty;
        }
        let collected = collect_pre_clear_rects(segments, target_size, pass.layout);
        if collected.is_empty() {
            return PreClearToken::Empty;
        }
        let rgba = [
            color.r as f32,
            color.g as f32,
            color.b as f32,
            color.a as f32,
        ];
        let mut instances = SmallVec::<[PreClearInstance; MAX_PRE_CLEAR_RECTS]>::new();
        let mut full_target = false;
        for rect in collected {
            let (rx, ry, rw, rh) = rect.scissor();
            let x = rx.min(target_size.0);
            let y = ry.min(target_size.1);
            let w = rw.min(target_size.0 - x);
            let h = rh.min(target_size.1 - y);
            if w == 0 || h == 0 {
                continue;
            }
            if x == 0 && y == 0 && w == target_size.0 && h == target_size.1 {
                full_target = true;
                break;
            }
            instances.push(PreClearInstance::from_rect([x, y, w, h], target_size, rgba));
        }
        if full_target {
            *load_op = wgpu::LoadOp::Load;
            instances.clear();
            instances.push(PreClearInstance::full_target(rgba));
        } else if instances.is_empty() {
            return PreClearToken::Empty;
        }
        let count = instances.len() as u32;
        let upload = recorder.upload_buffer(
            UploadAllocatorSpec::vertex(
                "ANV Pre-Clear Instance Buffer",
                size_of::<PreClearInstance>() as u64,
            ),
            device,
            bytemuck::cast_slice(&instances),
        );
        PreClearToken::Fill {
            depth: pass.depth,
            instances: upload,
            count,
        }
    }
}

pub(crate) struct AnvFastClear {
    resources: Option<WebPreClearResources>,
}

impl AnvFastClear {
    pub(crate) fn new(target: &GpuTarget, composition_format: wgpu::TextureFormat) -> Self {
        let resources = if target.anv_fast_clear_bug {
            log::info!("[gpu-init] Intel Gen12 Mesa ANV fast-clear pre-fill enabled");
            Some(WebPreClearResources::new(
                &target.device,
                composition_format,
            ))
        } else {
            None
        };
        Self { resources }
    }

    pub(crate) fn prepare_pass<C: FrameCommandRecorder>(
        &self,
        device: &wgpu::Device,
        recorder: &mut C,
        segments: PassSegments<'_>,
        pass: PreClearPass<'_>,
        load_op: &mut wgpu::LoadOp<wgpu::Color>,
    ) -> PreClearToken {
        match &self.resources {
            Some(resources) => resources.fill_blended(device, recorder, segments, pass, load_op),
            None => PreClearToken::Empty,
        }
    }

    pub(crate) fn draw_pre_clear(&self, pass: &mut TrackedPass<'_, '_>, token: &PreClearToken) {
        let PreClearToken::Fill {
            depth,
            instances,
            count,
        } = token
        else {
            return;
        };
        let Some(resources) = &self.resources else {
            return;
        };
        pass.set_pipeline(&resources.pipelines[depth.index()]);
        pass.set_vertex_buffer(0, instances.slice());
        pass.draw(0..4, 0..*count);
    }

    pub(crate) fn finish_pass(&self, _device: &wgpu::Device, _token: &PreClearToken) {}
}
