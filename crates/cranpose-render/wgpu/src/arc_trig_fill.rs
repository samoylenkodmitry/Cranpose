#[cfg(not(target_arch = "wasm32"))]
use std::sync::atomic::Ordering;
use std::{cell::Cell, sync::atomic::AtomicBool};

use cranpose_ui_graphics::{ShapeRecordBody, ShapeRecordCurve};
use smallvec::SmallVec;

use crate::{
    lazy_resource::{LazyGpuResource, Pending, QueuedBuild},
    pipeline_compiler::{CompileLane, PipelineCompiler, QueueState},
    render::build_pipeline_logged,
    run_store::RunBufferMode,
    shader_cache::PipelineCacheTarget,
    shared_shader::SharedShader,
};

const WORKGROUP: u32 = 64;
const BODY_ROW: u64 = size_of::<ShapeRecordBody>() as u64;
const CURVE_ROW: u64 = size_of::<ShapeRecordCurve>() as u64;

const _: () = assert!(BODY_ROW == 64 && std::mem::offset_of!(ShapeRecordBody, flags) == 36);
const _: () = assert!(CURVE_ROW == 32);

pub(crate) const FIRST_SCREEN_KEY: u64 = u64::MAX;

fn window_rows(limits: &wgpu::Limits) -> u64 {
    let alignment_rows = u64::from(limits.min_storage_buffer_offset_alignment)
        .div_ceil(CURVE_ROW)
        .max(1);
    let fit = (limits.max_storage_buffer_binding_size / BODY_ROW)
        .min(u64::from(limits.max_compute_workgroups_per_dimension) * u64::from(WORKGROUP))
        .min(u64::from(u32::MAX));
    fit / alignment_rows * alignment_rows
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn fits(limits: &wgpu::Limits) -> bool {
    limits.max_compute_workgroup_size_x >= WORKGROUP
        && limits.max_compute_invocations_per_workgroup >= WORKGROUP
        && window_rows(limits) > 0
}

pub(crate) struct ArcTrigFill {
    builder: FillBuilder,
    pipeline: LazyGpuResource<wgpu::ComputePipeline>,
    queued: QueuedBuild,
    compiler: PipelineCompiler,
    // Whether the frame's arcs go without the fill, which still compiles.
    compiling: bool,
    // Whether such an arc asked for it.
    awaited: Cell<bool>,
    bind_group_layout: wgpu::BindGroupLayout,
    window_rows: u64,
    #[cfg_attr(
        target_arch = "wasm32",
        expect(dead_code, reason = "the web build never marks the fill used")
    )]
    used: AtomicBool,
    recorder: crate::pipeline_recorder::PipelineRecorder,
}

#[derive(Clone)]
struct FillBuilder {
    device: wgpu::Device,
    backend: wgpu::Backend,
    cache: Option<wgpu::PipelineCache>,
    shader: SharedShader,
    layout: wgpu::PipelineLayout,
}

impl FillBuilder {
    fn build(&self) -> wgpu::ComputePipeline {
        build_pipeline_logged("arc trig fill", || {
            let stage = self
                .shader
                .compute_stage_with_bindings("cs_arc_trig", &[(0, &[1, 2])]);
            self.device
                .create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                    label: Some("Arc Trig Fill Pipeline"),
                    layout: Some(&self.layout),
                    module: &stage.module,
                    entry_point: Some(stage.entry.as_ref()),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    cache: self.cache.as_ref(),
                })
        })
    }
}

pub(crate) struct TrigBindings {
    windows: SmallVec<[wgpu::BindGroup; 1]>,
}

impl ArcTrigFill {
    pub(crate) fn new(
        device: &wgpu::Device,
        backend: wgpu::Backend,
        (cache, mode): (&PipelineCacheTarget, RunBufferMode),
        shader: SharedShader,
        recorder: crate::pipeline_recorder::PipelineRecorder,
        compiler: PipelineCompiler,
    ) -> Self {
        let table = |binding, read_only| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Arc Trig Fill Bind Group Layout"),
            entries: &[table(1, false), table(2, false)],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Arc Trig Fill Pipeline Layout"),
            bind_group_layouts: &[Some(&bind_group_layout)],
            immediate_size: 0,
        });
        Self {
            builder: FillBuilder {
                device: device.clone(),
                backend,
                cache: cache.cache.clone(),
                shader,
                layout,
            },
            pipeline: cache.arc_trig_fill_pipeline(mode),
            queued: QueuedBuild::default(),
            compiler,
            compiling: false,
            awaited: Cell::new(false),
            bind_group_layout,
            window_rows: window_rows(&device.limits()),
            used: AtomicBool::new(false),
            recorder,
        }
    }

    pub(crate) fn warm(&self) {
        self.queue(CompileLane::WarmUp);
    }

    fn queue(&self, lane: CompileLane) {
        if self.pipeline.get().is_some() || !self.queued.wants(&self.compiler, lane) {
            return;
        }
        let builder = self.builder.clone();
        self.queued.queue(
            &self.pipeline,
            &self.compiler,
            (lane, self.builder.backend),
            move || builder.build(),
        );
    }

    // Decides for the whole frame whether its arcs draw with the fill, so
    // that a pipeline that lands in the middle of it changes no part of it.
    pub(crate) fn begin_frame(&mut self) {
        self.awaited.set(false);
        self.compiling = self.compiler.holds_pipeline(self.pipeline.slot_addr())
            || (self.pipeline.get().is_none()
                && self.compiler.queue_state(self.queued.epoch()) != QueueState::BuildInline);
    }

    pub(crate) fn compiling(&self) -> bool {
        self.compiling
    }

    // Whether an arc of this frame has to go without the fill, whose build
    // it then puts ahead of the warm-ups.
    pub(crate) fn asked_while_compiling(&self) -> bool {
        if self.compiling && !self.awaited.replace(true) {
            self.note_used();
            self.queue(CompileLane::Demanded);
        }
        self.compiling
    }

    // The build that arcs of this frame wait for, once one does.
    pub(crate) fn awaited(&self) -> Option<Pending<wgpu::ComputePipeline>> {
        self.awaited
            .get()
            .then(|| self.pipeline.pending_at(self.queued.epoch()))
    }

    fn note_used(&self) {
        #[cfg(not(target_arch = "wasm32"))]
        if !self.used.swap(true, Ordering::Relaxed) {
            self.recorder
                .note_shape(FIRST_SCREEN_KEY, self.recorder.in_first_screen());
        }
    }

    fn pipeline(&self) -> &wgpu::ComputePipeline {
        self.pipeline
            .for_draw(&self.recorder, self.builder.backend, || {
                self.builder.build()
            })
    }

    // Bindings over `rows` records whose bodies and curves start at the
    // given offsets, which may share a buffer: both bind as writable
    // storage, so one buffer takes a single usage in the dispatch.
    pub(crate) fn bind(
        &self,
        (bodies, bodies_offset): (&wgpu::Buffer, u64),
        (curves, curves_offset): (&wgpu::Buffer, u64),
        rows: u64,
    ) -> TrigBindings {
        let windows = (0..rows.div_ceil(self.window_rows))
            .map(|index| {
                let first = index * self.window_rows;
                let count = self.window_rows.min(rows - first);
                let window = |buffer, base: u64, row| {
                    wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer,
                        offset: base + first * row,
                        size: wgpu::BufferSize::new(count * row),
                    })
                };
                self.builder
                    .device
                    .create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("Arc Trig Fill Bind Group"),
                        layout: &self.bind_group_layout,
                        entries: &[
                            wgpu::BindGroupEntry {
                                binding: 1,
                                resource: window(bodies, bodies_offset, BODY_ROW),
                            },
                            wgpu::BindGroupEntry {
                                binding: 2,
                                resource: window(curves, curves_offset, CURVE_ROW),
                            },
                        ],
                    })
            })
            .collect();
        TrigBindings { windows }
    }

    pub(crate) fn dispatch(
        &self,
        pass: &mut wgpu::ComputePass<'_>,
        bindings: &TrigBindings,
        rows: u32,
    ) {
        self.note_used();
        pass.set_pipeline(self.pipeline());
        let mut remaining = u64::from(rows);
        for window in &bindings.windows {
            if remaining == 0 {
                break;
            }
            let count = remaining.min(self.window_rows);
            pass.set_bind_group(0, window, &[]);
            pass.dispatch_workgroups(
                u32::try_from(count.div_ceil(u64::from(WORKGROUP)))
                    .expect("a window's workgroups fit a dispatch"),
                1,
                1,
            );
            remaining -= count;
        }
    }
}
