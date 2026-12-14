//! Static `naga` IR verification for trusted-WGSL host compositor backdrop
//! shaders.
//!
//! Enforces the effect-agnostic compositor safety invariants without pulling
//! in `naga`'s WGSL parser frontend:
//! - fragment stage only (with optional vertex stage; compute/mesh/task rejected)
//! - uniform block bounded to `<= 256` bytes by default
//! - zero storage buffers, zero storage textures, zero image writes
//! - zero atomic types or atomic instructions
//! - zero workgroup memory, barriers, ray queries, or readback/query channels

use std::fmt;

use naga::{
    AddressSpace, Block, ImageClass, ImageDimension, Module, ShaderStage, Statement, TypeInner,
    proc::Layouter, valid::ModuleInfo,
};

/// Resource limits enforced on a trusted-WGSL compositor backdrop shader module.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TrustedBackdropWgslLimits {
    /// Maximum byte size of the module's uniform buffer binding (default `256`).
    pub max_uniform_bytes: u32,
    /// Maximum sampled 2D backdrop texture bindings (default `1`).
    pub max_sampled_textures: u32,
    /// Maximum non-comparison sampler bindings (default `1`).
    pub max_samplers: u32,
}

impl Default for TrustedBackdropWgslLimits {
    fn default() -> Self {
        Self {
            max_uniform_bytes: 256,
            max_sampled_textures: 1,
            max_samplers: 1,
        }
    }
}

/// Static facts extracted from a verified trusted-WGSL backdrop shader module.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrustedBackdropShaderFacts {
    /// Name of the single verified `@fragment` entry point.
    pub fragment_entry: String,
    /// Byte size of the uniform buffer binding (`0` when no uniform buffer is declared).
    pub uniform_bytes: u32,
    /// Count of sampled 2D texture bindings.
    pub sampled_textures: u32,
    /// Count of sampler bindings.
    pub samplers: u32,
    /// Whether the fragment entry point ignores `@builtin(position)`.
    pub position_independent: bool,
    /// Whether any function queries `textureDimensions` on the input texture.
    pub queries_input_size: bool,
}

/// Reason a shader module failed trusted-WGSL compositor backdrop verification.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TrustedBackdropWgslError {
    /// Module declared no `@fragment` entry point.
    MissingFragmentEntryPoint,
    /// Module declared more than one `@fragment` entry point.
    MultipleFragmentEntryPoints {
        /// Number of fragment entry points found.
        count: usize,
    },
    /// Module declared a non-graphics stage (such as `@compute`, `@task`, or `@mesh`).
    DisallowedStage {
        /// Disallowed stage kind.
        stage: ShaderStage,
        /// Entry point name.
        name: String,
    },
    /// Module declared or wrote to a storage buffer or storage texture.
    StorageAccessForbidden {
        /// Offending symbol or operation description.
        detail: String,
    },
    /// Module used an atomic type or atomic operation.
    AtomicForbidden {
        /// Offending symbol or operation description.
        detail: String,
    },
    /// Module declared workgroup shared memory.
    WorkgroupMemoryForbidden {
        /// Offending global variable name.
        name: String,
    },
    /// Module contained a workgroup control/memory barrier or uniform workgroup load.
    BarrierForbidden,
    /// Module declared immediate / push-constant data.
    ImmediateDataForbidden {
        /// Offending global variable name.
        name: String,
    },
    /// Module declared more than one uniform buffer binding.
    TooManyUniformBuffers {
        /// Number of uniform buffers found.
        count: u32,
    },
    /// Module's uniform buffer exceeded the configured byte limit.
    UniformBlockTooLarge {
        /// Actual uniform buffer layout size, in bytes.
        bytes: u32,
        /// Maximum permitted size, in bytes.
        max_bytes: u32,
    },
    /// Module declared more sampled textures than permitted.
    TooManySampledTextures {
        /// Number of sampled 2D textures found.
        count: u32,
        /// Maximum permitted count.
        max: u32,
    },
    /// Module declared more samplers than permitted.
    TooManySamplers {
        /// Number of samplers found.
        count: u32,
        /// Maximum permitted count.
        max: u32,
    },
    /// Module declared a disallowed binding, address space, or type (such as
    /// depth/multisampled/3D textures, ray queries, or acceleration structures).
    DisallowedBindingOrType {
        /// Description of the disallowed construct.
        detail: String,
    },
    /// Module's type layout could not be computed.
    LayoutInvalid(String),
}

impl fmt::Display for TrustedBackdropWgslError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingFragmentEntryPoint => {
                write!(
                    f,
                    "trusted backdrop shader must declare one @fragment entry point"
                )
            }
            Self::MultipleFragmentEntryPoints { count } => {
                write!(
                    f,
                    "trusted backdrop shader declared {count} @fragment entry points (expected 1)"
                )
            }
            Self::DisallowedStage { stage, name } => {
                write!(
                    f,
                    "trusted backdrop shader entry point `{name}` uses disallowed stage {stage:?}"
                )
            }
            Self::StorageAccessForbidden { detail } => {
                write!(
                    f,
                    "trusted backdrop shader forbids storage access: {detail}"
                )
            }
            Self::AtomicForbidden { detail } => {
                write!(f, "trusted backdrop shader forbids atomics: {detail}")
            }
            Self::WorkgroupMemoryForbidden { name } => {
                write!(
                    f,
                    "trusted backdrop shader forbids workgroup memory `{name}`"
                )
            }
            Self::BarrierForbidden => {
                write!(
                    f,
                    "trusted backdrop shader forbids execution/memory barriers"
                )
            }
            Self::ImmediateDataForbidden { name } => {
                write!(f, "trusted backdrop shader forbids immediate data `{name}`")
            }
            Self::TooManyUniformBuffers { count } => {
                write!(
                    f,
                    "trusted backdrop shader declared {count} uniform buffers (limit 1)"
                )
            }
            Self::UniformBlockTooLarge { bytes, max_bytes } => {
                write!(
                    f,
                    "trusted backdrop shader uniform block is {bytes} bytes (limit {max_bytes})"
                )
            }
            Self::TooManySampledTextures { count, max } => {
                write!(
                    f,
                    "trusted backdrop shader declared {count} sampled textures (limit {max})"
                )
            }
            Self::TooManySamplers { count, max } => {
                write!(
                    f,
                    "trusted backdrop shader declared {count} samplers (limit {max})"
                )
            }
            Self::DisallowedBindingOrType { detail } => {
                write!(
                    f,
                    "trusted backdrop shader uses disallowed binding or type: {detail}"
                )
            }
            Self::LayoutInvalid(err) => {
                write!(
                    f,
                    "trusted backdrop shader layout computation failed: {err}"
                )
            }
        }
    }
}

impl std::error::Error for TrustedBackdropWgslError {}

/// Verifies that a validated `naga` module obeys all trusted-WGSL compositor
/// backdrop invariants under `limits`.
pub fn validate_trusted_backdrop_module(
    module: &Module,
    info: &ModuleInfo,
    limits: TrustedBackdropWgslLimits,
) -> Result<TrustedBackdropShaderFacts, TrustedBackdropWgslError> {
    let (fragment_index, fragment_entry) = check_entry_points(module)?;
    check_types(module)?;
    let mut layouter = Layouter::default();
    layouter
        .update(module.to_ctx())
        .map_err(|err| TrustedBackdropWgslError::LayoutInvalid(err.to_string()))?;
    let bindings = check_globals(module, &layouter, limits)?;
    check_functions(module)?;

    Ok(TrustedBackdropShaderFacts {
        fragment_entry,
        uniform_bytes: bindings.uniform_bytes,
        sampled_textures: bindings.sampled_textures,
        samplers: bindings.samplers,
        position_independent: crate::fragment_position_independent(module, info, fragment_index),
        queries_input_size: crate::queries_input_size(module),
    })
}

fn check_entry_points(module: &Module) -> Result<(usize, String), TrustedBackdropWgslError> {
    let mut fragment: Option<(usize, String)> = None;
    let mut fragment_count = 0_usize;
    for (index, entry) in module.entry_points.iter().enumerate() {
        match entry.stage {
            ShaderStage::Fragment => {
                fragment_count += 1;
                if fragment.is_none() {
                    fragment = Some((index, entry.name.clone()));
                }
            }
            ShaderStage::Vertex => {}
            other => {
                return Err(TrustedBackdropWgslError::DisallowedStage {
                    stage: other,
                    name: entry.name.clone(),
                });
            }
        }
    }
    if fragment_count > 1 {
        return Err(TrustedBackdropWgslError::MultipleFragmentEntryPoints {
            count: fragment_count,
        });
    }
    fragment.ok_or(TrustedBackdropWgslError::MissingFragmentEntryPoint)
}

fn check_types(module: &Module) -> Result<(), TrustedBackdropWgslError> {
    for (_, ty) in module.types.iter() {
        let label = ty.name.as_deref().unwrap_or("<anonymous>");
        match &ty.inner {
            TypeInner::Atomic(_) => {
                return Err(TrustedBackdropWgslError::AtomicForbidden {
                    detail: format!("type `{label}`"),
                });
            }
            TypeInner::Image {
                class: ImageClass::Storage { .. },
                ..
            } => {
                return Err(TrustedBackdropWgslError::StorageAccessForbidden {
                    detail: format!("storage image type `{label}`"),
                });
            }
            TypeInner::AccelerationStructure { .. } | TypeInner::RayQuery { .. } => {
                return Err(TrustedBackdropWgslError::DisallowedBindingOrType {
                    detail: format!("ray-tracing type `{label}`"),
                });
            }
            TypeInner::BindingArray { .. } => {
                return Err(TrustedBackdropWgslError::DisallowedBindingOrType {
                    detail: format!("binding array `{label}`"),
                });
            }
            _ => {}
        }
    }
    Ok(())
}

struct VerifiedBindings {
    uniform_bytes: u32,
    sampled_textures: u32,
    samplers: u32,
}

fn check_globals(
    module: &Module,
    layouter: &Layouter,
    limits: TrustedBackdropWgslLimits,
) -> Result<VerifiedBindings, TrustedBackdropWgslError> {
    let mut uniform_buffers = 0_u32;
    let mut uniform_bytes = 0_u32;
    let mut sampled_textures = 0_u32;
    let mut samplers = 0_u32;

    for (_, global) in module.global_variables.iter() {
        let name = global.name.as_deref().unwrap_or("<unnamed>");
        match global.space {
            AddressSpace::Uniform => {
                uniform_buffers += 1;
                if uniform_buffers > 1 {
                    return Err(TrustedBackdropWgslError::TooManyUniformBuffers {
                        count: uniform_buffers,
                    });
                }
                let size = layouter[global.ty].size;
                if size > limits.max_uniform_bytes {
                    return Err(TrustedBackdropWgslError::UniformBlockTooLarge {
                        bytes: size,
                        max_bytes: limits.max_uniform_bytes,
                    });
                }
                uniform_bytes = size;
            }
            AddressSpace::Handle => {
                check_handle_global(
                    module,
                    global.ty,
                    name,
                    limits,
                    &mut sampled_textures,
                    &mut samplers,
                )?;
            }
            AddressSpace::Storage { .. } => {
                return Err(TrustedBackdropWgslError::StorageAccessForbidden {
                    detail: format!("storage global `{name}`"),
                });
            }
            AddressSpace::WorkGroup => {
                return Err(TrustedBackdropWgslError::WorkgroupMemoryForbidden {
                    name: name.to_string(),
                });
            }
            AddressSpace::Immediate => {
                return Err(TrustedBackdropWgslError::ImmediateDataForbidden {
                    name: name.to_string(),
                });
            }
            AddressSpace::Private | AddressSpace::Function => {}
            other => {
                return Err(TrustedBackdropWgslError::DisallowedBindingOrType {
                    detail: format!("global `{name}` in address space {other:?}"),
                });
            }
        }
    }

    Ok(VerifiedBindings {
        uniform_bytes,
        sampled_textures,
        samplers,
    })
}

fn check_handle_global(
    module: &Module,
    ty: naga::Handle<naga::Type>,
    name: &str,
    limits: TrustedBackdropWgslLimits,
    sampled_textures: &mut u32,
    samplers: &mut u32,
) -> Result<(), TrustedBackdropWgslError> {
    match &module.types[ty].inner {
        TypeInner::Image {
            dim: ImageDimension::D2,
            arrayed: false,
            class: ImageClass::Sampled { multi: false, .. },
        } => {
            *sampled_textures += 1;
            if *sampled_textures > limits.max_sampled_textures {
                return Err(TrustedBackdropWgslError::TooManySampledTextures {
                    count: *sampled_textures,
                    max: limits.max_sampled_textures,
                });
            }
            Ok(())
        }
        TypeInner::Image {
            class: ImageClass::Storage { .. },
            ..
        } => Err(TrustedBackdropWgslError::StorageAccessForbidden {
            detail: format!("storage texture `{name}`"),
        }),
        TypeInner::Sampler { comparison: false } => {
            *samplers += 1;
            if *samplers > limits.max_samplers {
                return Err(TrustedBackdropWgslError::TooManySamplers {
                    count: *samplers,
                    max: limits.max_samplers,
                });
            }
            Ok(())
        }
        other => Err(TrustedBackdropWgslError::DisallowedBindingOrType {
            detail: format!("handle `{name}` of type {other:?}"),
        }),
    }
}

fn check_functions(module: &Module) -> Result<(), TrustedBackdropWgslError> {
    for (_, function) in module.functions.iter() {
        check_block(&function.body)?;
    }
    for entry in &module.entry_points {
        check_block(&entry.function.body)?;
    }
    Ok(())
}

fn check_block(block: &Block) -> Result<(), TrustedBackdropWgslError> {
    for stmt in block {
        match stmt {
            Statement::Block(inner) => check_block(inner)?,
            Statement::If { accept, reject, .. } => {
                check_block(accept)?;
                check_block(reject)?;
            }
            Statement::Switch { cases, .. } => {
                for case in cases {
                    check_block(&case.body)?;
                }
            }
            Statement::Loop {
                body, continuing, ..
            } => {
                check_block(body)?;
                check_block(continuing)?;
            }
            Statement::ImageStore { .. } => {
                return Err(TrustedBackdropWgslError::StorageAccessForbidden {
                    detail: "textureStore statement".to_string(),
                });
            }
            Statement::Atomic { .. } | Statement::ImageAtomic { .. } => {
                return Err(TrustedBackdropWgslError::AtomicForbidden {
                    detail: "atomic statement".to_string(),
                });
            }
            Statement::ControlBarrier(_)
            | Statement::MemoryBarrier(_)
            | Statement::WorkGroupUniformLoad { .. } => {
                return Err(TrustedBackdropWgslError::BarrierForbidden);
            }
            Statement::RayQuery { .. } => {
                return Err(TrustedBackdropWgslError::DisallowedBindingOrType {
                    detail: "ray query statement".to_string(),
                });
            }
            _ => {}
        }
    }
    Ok(())
}
