use std::sync::Arc;

use crate::{
    frame_graph::FrameCommandRecorder,
    lazy_resource::{LazyGpuResource, Pending},
    pipeline_compiler::{CompileLane, PipelineCompiler},
    pipeline_recorder::PipelineRecorder,
    shared_shader::SharedShader,
};

#[derive(Clone, Copy)]
pub(crate) struct OutputEncodeContext<'a> {
    pub(crate) device: &'a Arc<wgpu::Device>,
    pub(crate) compiler: &'a PipelineCompiler,
    pub(crate) backend: wgpu::Backend,
    pub(crate) recorder: &'a PipelineRecorder,
}

pub(crate) struct OutputConverter {
    bind_group_layout: wgpu::BindGroupLayout,
    pipeline: LazyGpuResource<wgpu::RenderPipeline>,
    shader: SharedShader,
    format: wgpu::TextureFormat,
}

impl OutputConverter {
    pub(crate) fn new(
        device: &wgpu::Device,
        backend: wgpu::Backend,
        format: wgpu::TextureFormat,
    ) -> Self {
        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Output Conversion Bind Group Layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            }],
        });
        let shader = SharedShader::new(
            device,
            backend,
            "Output Conversion Shader",
            crate::shaders::OUTPUT_CONVERSION,
            &[Some(&bind_group_layout)],
        );
        Self {
            bind_group_layout,
            pipeline: LazyGpuResource::new("output-conversion"),
            shader,
            format,
        }
    }

    fn build_pipeline(
        device: &wgpu::Device,
        shader: &SharedShader,
        format: wgpu::TextureFormat,
    ) -> wgpu::RenderPipeline {
        let module = shader.module();
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Output Conversion Pipeline"),
            layout: Some(shader.layout()),
            vertex: wgpu::VertexState {
                module,
                entry_point: Some("vs_main"),
                buffers: &[],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: Default::default(),
            }),
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        })
    }

    #[cfg(target_arch = "wasm32")]
    pub(crate) fn warm(
        &self,
        device: &Arc<wgpu::Device>,
        compiler: &PipelineCompiler,
        backend: wgpu::Backend,
    ) {
        if backend != wgpu::Backend::Gl || !compiler.takes_warm_ups() {
            return;
        }
        let device = Arc::clone(device);
        let shader = self.shader.clone();
        let format = self.format;
        self.pipeline
            .queue_lazy(compiler, CompileLane::WarmUp, backend, move || {
                move || Self::build_pipeline(&device, &shader, format)
            });
    }

    fn pipeline_ready(
        &self,
        device: &Arc<wgpu::Device>,
        compiler: &PipelineCompiler,
        backend: wgpu::Backend,
        recorder: &PipelineRecorder,
    ) -> Result<&wgpu::RenderPipeline, Pending<wgpu::RenderPipeline>> {
        if backend == wgpu::Backend::Gl && compiler.is_active() {
            if let Some(pipeline) = self.pipeline.get()
                && pipeline.await_ready()
            {
                return Ok(pipeline);
            }
            let device = Arc::clone(device);
            let shader = self.shader.clone();
            let format = self.format;
            self.pipeline
                .queue_lazy(compiler, CompileLane::Required, backend, move || {
                    move || Self::build_pipeline(&device, &shader, format)
                });
            return Err(self.pipeline.pending());
        }
        Ok(self.pipeline.for_draw(recorder, backend, || {
            Self::build_pipeline(device, &self.shader, self.format)
        }))
    }

    pub(crate) fn bind_group(
        &self,
        device: &wgpu::Device,
        source: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Output Conversion Bind Group"),
            layout: &self.bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(source),
            }],
        })
    }

    pub(crate) fn encode<C: FrameCommandRecorder>(
        &self,
        ctx: OutputEncodeContext<'_>,
        recorder: &mut C,
        destination: &wgpu::TextureView,
        bind_group: &wgpu::BindGroup,
    ) -> Option<Pending<wgpu::RenderPipeline>> {
        let pipeline =
            match self.pipeline_ready(ctx.device, ctx.compiler, ctx.backend, ctx.recorder) {
                Ok(pipeline) => pipeline,
                Err(pending) => return Some(pending),
            };
        let mut pass = recorder.begin_color_pass(
            "Output Conversion Pass",
            destination,
            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
        );
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, bind_group, &[]);
        pass.draw(0..3, 0..1);
        None
    }
}
