/*! The [`StageCompiler`] type, for validating and compiling programmable stages. */

use alloc::{
    borrow::Cow,
    boxed::Box,
    string::{String, ToString as _},
    sync::Arc,
};
use core::mem::ManuallyDrop;

use crate::{
    binding_model::PipelineLayout,
    device::Device,
    hal_label,
    pipeline::{self, CreatePipelineError, ShaderModuleState},
    resource::ParentDevice as _,
    validation,
};

/// Validates a stage of a Naga module against the pipeline of a
/// [`StageCompiler`] and generates its hal module.
pub(crate) type CompileNagaStage = fn(
    &mut StageCompiler<'_>,
    &pipeline::ShaderModule,
    (&hal::NagaShader, wgt::ShaderRuntimeChecks),
    (validation::ShaderStageForValidation, &str),
    &naga::back::PipelineConstants,
) -> Result<Box<dyn hal::DynShaderModule>, CreatePipelineError>;

/// State for validating and compiling a pipeline's programmable stages.
///
/// Lifecycle:
///
/// -   Call [`StageCompiler::new`] to begin building a pipeline.
///
/// -   For each programmable stage, in processing order:
///
///     -   Call [`StageCompiler::compile`] to validate the stage and compile a
///         hal module for it. On success, this updates the IO tracking to
///         reflect the stage's outputs and returns a [`CompiledStage`] owning
///         the hal module. (For passthrough shaders, this just borrows a
///         reference to the provided hal module.)
///
/// -   Construct your `wgpu_hal` pipeline, populating the descriptor with
///     [`wgpu_hal::ProgrammableStage`]s obtained by calling [`to_hal`] on each
///     `CompiledStage`.
///
/// -   Drop the `CompiledStage` values, to free any hal shader modules we
///     generated just for this pipeline.
///
/// [`to_hal`]: CompiledStage::to_hal
pub struct StageCompiler<'d> {
    device: &'d Arc<Device>,

    /// The primitive topology for render and mesh pipelines. `None` on compute pipelines.
    primitive_topology: Option<wgt::PrimitiveTopology>,

    /// Resource usage accumulated across all of the pipeline's stages.
    pub resources: validation::PipelineResources,

    /// The outputs of the most recently compiled stage.
    pub io: validation::StageIo,

    /// Stages checked against their Naga module's interface.
    pub validated: wgt::ShaderStages,
}

/// A validated pipeline stage, ready to be passed to `wgpu_hal`.
///
/// For non-passthrough modules, this owns some stage's hal module while we
/// create a pipeline that uses it. Call [`to_hal`] to borrow a
/// [`wgpu_hal::ProgrammableStage`] from this that you can use in the hal
/// pipeline descriptor.
///
/// [`to_hal`]: Self::to_hal
pub struct CompiledStage<'a> {
    module: StageModule<'a>,
    pub entry_point: String,
    constants: Cow<'a, naga::back::PipelineConstants>,
    zero_initialize_workgroup_memory: bool,
}

/// A `wgpu_hal` shader module, either owned or borrowed.
///
/// For ordinary shader stages, this owns the hal module we generated especially
/// for that stage. For passthrough modules, this borrows a reference to the
/// provided hal module.
enum StageModule<'a> {
    Generated(GeneratedModule<'a>),
    Passthrough(&'a dyn hal::DynShaderModule),
}

/// A `wgpu_hal` shader module generated at pipeline creation time.
///
/// Dropping this value takes care of destroying the hal module.
struct GeneratedModule<'a> {
    device: &'a Device,
    raw: ManuallyDrop<Box<dyn hal::DynShaderModule>>,
}

impl Drop for GeneratedModule<'_> {
    fn drop(&mut self) {
        // SAFETY: We never use `self.raw` again.
        let raw = unsafe { ManuallyDrop::take(&mut self.raw) };
        unsafe { self.device.raw().destroy_shader_module(raw) };
    }
}

impl<'d> StageCompiler<'d> {
    /// Begin validating a pipeline's stages.
    ///
    /// If `layout` is `None`, derive the pipeline's layout from its stages.
    /// The first stage's inputs are `inputs`.
    pub fn new(
        device: &'d Arc<Device>,
        layout: Option<Arc<PipelineLayout>>,
        inputs: validation::StageIo,
        primitive_topology: Option<wgt::PrimitiveTopology>,
    ) -> Self {
        let layout = match layout {
            Some(layout) => validation::BindingLayoutSource::Provided(layout),
            None => validation::BindingLayoutSource::new_derived(&device.limits),
        };
        Self {
            device,
            primitive_topology,
            resources: validation::PipelineResources::new(layout),
            io: inputs,
            validated: wgt::ShaderStages::empty(),
        }
    }

    /// Validate and compile the next stage of the pipeline.
    ///
    /// For Naga shader modules, validate the module using the provided override
    /// values, and generate a `wgpu_hal` shader module from it. Update `self`
    /// to reflect this stage's outputs and resource usage.
    ///
    /// Passthrough modules cannot be checked, and are an error if the
    /// pipeline's layout is being derived.
    ///
    /// In either case, on success, return a [`CompiledStage`] that owns (in the
    /// Naga case) or borrows (in the passthrough case) the hal module.
    pub fn compile<'a>(
        &mut self,
        desc: &'a pipeline::ProgrammableStageDescriptor<'_>,
        stage: validation::ShaderStageForValidation,
    ) -> Result<CompiledStage<'a>, CreatePipelineError>
    where
        'd: 'a,
    {
        let stage_bit = stage.to_wgt_bit();
        let stage_err = |error| CreatePipelineError::Stage {
            stage: stage_bit,
            error,
        };

        let shader_module = &desc.module;
        let state = shader_module
            .state()
            .map_err(Into::into)
            .map_err(stage_err)?;
        shader_module.same_device(self.device)?;

        let entry_point = shader_module
            .finalize_entry_point_name(stage.to_naga(), desc.entry_point.as_deref())
            .map_err(stage_err)?;

        match *state {
            ShaderModuleState::NagaModule {
                ref shader,
                runtime_checks,
                compile,
            } => {
                let raw = compile(
                    self,
                    shader_module,
                    (shader, runtime_checks),
                    (stage, &entry_point),
                    &desc.constants,
                )?;
                Ok(CompiledStage {
                    module: StageModule::Generated(GeneratedModule {
                        device: self.device,
                        raw: ManuallyDrop::new(raw),
                    }),
                    entry_point,
                    // The overrides have already been applied.
                    constants: Cow::Owned(Default::default()),
                    zero_initialize_workgroup_memory: desc.zero_initialize_workgroup_memory,
                })
            }
            ShaderModuleState::Passthrough { ref raw, .. } => {
                if let validation::BindingLayoutSource::Derived(_) = self.resources.layout {
                    return Err(CreatePipelineError::Implicit(
                        pipeline::ImplicitLayoutError::Passthrough(stage_bit),
                    ));
                }
                Ok(CompiledStage {
                    module: StageModule::Passthrough(&**raw),
                    entry_point,
                    constants: Cow::Borrowed(&desc.constants),
                    zero_initialize_workgroup_memory: desc.zero_initialize_workgroup_memory,
                })
            }
        }
    }
}

impl CompiledStage<'_> {
    pub fn to_hal(&self) -> hal::ProgrammableStage<'_, dyn hal::DynShaderModule> {
        let module = match self.module {
            StageModule::Generated(ref generated) => &**generated.raw,
            StageModule::Passthrough(raw) => raw,
        };
        hal::ProgrammableStage {
            module,
            entry_point: &self.entry_point,
            constants: &self.constants,
            zero_initialize_workgroup_memory: self.zero_initialize_workgroup_memory,
        }
    }
}

/// The code of the stages of a module that naga holds as IR. Only such a
/// module names it.
pub(super) fn compile_naga_stage(
    compiler: &mut StageCompiler<'_>,
    shader_module: &pipeline::ShaderModule,
    (shader, runtime_checks): (&hal::NagaShader, wgt::ShaderRuntimeChecks),
    (stage, entry_point): (validation::ShaderStageForValidation, &str),
    constants: &naga::back::PipelineConstants,
) -> Result<Box<dyn hal::DynShaderModule>, CreatePipelineError> {
    let stage_bit = stage.to_wgt_bit();
    let stage_err = |error| CreatePipelineError::Stage {
        stage: stage_bit,
        error,
    };
    let (module, info) = naga::back::pipeline_constants::process_overrides(
        &shader.module,
        &shader.info,
        Some((stage.to_naga(), entry_point)),
        constants,
    )
    .map_err(|error| CreatePipelineError::PipelineConstants {
        stage: stage_bit,
        message: error.to_string(),
    })?;

    let interface =
        validation::Interface::new(&module, &info, compiler.device.limits.clone());
    compiler.io = interface
        .check_stage(
            &mut compiler.resources,
            entry_point,
            stage,
            core::mem::take(&mut compiler.io),
            compiler.primitive_topology,
        )
        .map_err(stage_err)?;
    compiler.validated |= stage_bit;

    // `process_overrides` returns a fresh copy when the module has overrides
    // or more than one entry point. Otherwise the hal module shares the
    // shader module's IR.
    let hal_shader = hal::ShaderInput::Naga(hal::NagaShader::new(
        match module {
            Cow::Borrowed(_) => Arc::clone(&shader.module),
            Cow::Owned(module) => Arc::new(module),
        },
        match info {
            Cow::Borrowed(_) => Arc::clone(&shader.info),
            Cow::Owned(info) => Arc::new(info),
        },
        shader.debug_source.clone(),
    ));
    let hal_desc = hal::ShaderModuleDescriptor {
        label: hal_label(
            Some(shader_module.label.as_str()).filter(|label| !label.is_empty()),
            compiler.device.instance_flags,
        ),
        runtime_checks,
    };
    unsafe {
        compiler.device
            .raw()
            .create_shader_module(&hal_desc, hal_shader)
    }
    .map_err(|error| match error {
        hal::ShaderError::Device(error) => {
            CreatePipelineError::Device(compiler.device.handle_hal_error(error))
        }
        hal::ShaderError::Compilation(message) => CreatePipelineError::Internal {
            stage: stage_bit,
            message,
        },
    })
}
