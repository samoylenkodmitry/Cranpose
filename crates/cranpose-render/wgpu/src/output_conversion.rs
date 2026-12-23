use std::sync::Arc;

use crate::{
    fixed_pipeline::FixedPipeline,
    frame_graph::FrameCommandRecorder,
    pipeline_compiler::{CompileLane, CompilerSend, PipelineCompiler},
    pipeline_recorder::PipelineRecorder,
    shader_cache::PipelineCacheTarget,
    shared_shader::SharedShader,
};

const LABEL: &str = "output/conversion";

pub(crate) struct OutputConverter {
    device: Arc<wgpu::Device>,
    backend: wgpu::Backend,
    cache: Option<wgpu::PipelineCache>,
    bind_group_layout: wgpu::BindGroupLayout,
    pipeline: FixedPipeline,
    shader: SharedShader,
    format: wgpu::TextureFormat,
}

impl OutputConverter {
    pub(crate) fn new(
        device: &Arc<wgpu::Device>,
        backend: wgpu::Backend,
        cache: &PipelineCacheTarget,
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
            device: Arc::clone(device),
            backend,
            cache: cache.cache.clone(),
            bind_group_layout,
            pipeline: cache.fixed_pipeline(format, LABEL),
            shader,
            format,
        }
    }

    pub(crate) fn pipeline(&self) -> &FixedPipeline {
        &self.pipeline
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn format(&self) -> wgpu::TextureFormat {
        self.format
    }

    // Whether the conversion can draw in this frame. Its build goes ahead of
    // every other one until then, because the frame shows nothing without it.
    pub(crate) fn ready(&self, recorder: &PipelineRecorder, compiler: &PipelineCompiler) -> bool {
        self.pipeline
            .when_ready_on_lane(
                recorder,
                compiler,
                CompileLane::StandIn,
                self.backend,
                || self.job(),
            )
            .is_some()
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn queue(&self, compiler: &PipelineCompiler) {
        self.pipeline
            .queue(compiler, CompileLane::StandIn, self.backend, self.job());
    }

    pub(crate) fn for_frame(&self, recorder: &PipelineRecorder) -> &wgpu::RenderPipeline {
        self.pipeline
            .for_draw(recorder, self.backend, || self.job()())
    }

    // The pipeline for a capture, which no launch builds ahead for.
    pub(crate) fn for_capture(&self, recorder: &PipelineRecorder) -> &wgpu::RenderPipeline {
        self.pipeline.build_ahead(recorder, self.backend, || {
            crate::render::build_for_capture(self.job())
        })
    }

    pub(crate) fn job(&self) -> impl FnOnce() -> wgpu::RenderPipeline + CompilerSend + 'static {
        let device = Arc::clone(&self.device);
        let cache = self.cache.clone();
        let shader = self.shader.clone();
        let format = self.format;
        move || {
            let stages = shader.stages(("vs_main", "fs_main"), &[]);
            crate::render::create_render_pipeline_logged(
                &device,
                cache.as_ref(),
                LABEL,
                wgpu::RenderPipelineDescriptor {
                    label: Some("Output Conversion Pipeline"),
                    layout: Some(shader.layout()),
                    vertex: stages.vertex_state(&[]),
                    fragment: Some(stages.fragment_state(&[Some(wgpu::ColorTargetState {
                        format,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })])),
                    primitive: Default::default(),
                    depth_stencil: None,
                    multisample: Default::default(),
                    multiview_mask: None,
                    cache: None,
                },
            )
        }
    }

    pub(crate) fn bind_group(&self, source: &wgpu::TextureView) -> wgpu::BindGroup {
        self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Output Conversion Bind Group"),
            layout: &self.bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(source),
            }],
        })
    }
}

pub(crate) fn encode_conversion<C: FrameCommandRecorder>(
    recorder: &mut C,
    destination: &wgpu::TextureView,
    bind_group: &wgpu::BindGroup,
    pipeline: &wgpu::RenderPipeline,
) {
    let mut pass = recorder.begin_color_pass(
        "Output Conversion Pass",
        destination,
        wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
    );
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, bind_group, &[]);
    pass.draw(0..3, 0..1);
}
