//! The variants of the pipelines of an app's shader: a shaded surface's and a volume's.

use cranpose_ui_graphics::space::Multisample;

use super::{Blend, Depth, PipelineSpec, ScenePipeline, Stencil};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SoftShadowMode {
    Direct,
    Masked,
}

/// Which of a shaded surface's shader's pipelines a draw takes.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ShadedVariant {
    /// The surfaces of a scene's own space without shadows.
    Plain,
    /// The surfaces of a scene's own space with hard shadows (light size zero).
    Shadowed,
    // The surfaces of a scene's own space with direct full-resolution soft PCSS shadows.
    ShadowedSoft,
    // The opaque surfaces of a scene's own space reading the half-resolution soft-shadow mask.
    ShadowedSoftMasked,
    /// The surfaces in a portal's space, inside its window.
    Portal,
    // The glowing surfaces of a scene's own space, added onto the page.
    Glow,
    // The glowing surfaces in a portal's space, added inside its window.
    PortalGlow,
    // The surfaces of `Plain` that hide all that lies behind them.
    PlainOpaque,
    // The surfaces of `Shadowed` that hide all that lies behind them.
    ShadowedOpaque,
}

impl ShadedVariant {
    // The fixed pipeline whose targets the variant takes. A surface of a
    // variant that hides what lies behind it draws with it until its
    // shader builds; a glowing one draws nothing until then.
    pub(crate) fn lit(self) -> ScenePipeline {
        match self {
            Self::Plain | Self::PlainOpaque => ScenePipeline::Plain,
            Self::Shadowed | Self::ShadowedOpaque => ScenePipeline::Shadowed,
            Self::ShadowedSoft => ScenePipeline::ShadowedSoft,
            Self::ShadowedSoftMasked => ScenePipeline::ShadowedSoftMasked,
            Self::Portal => ScenePipeline::Portal,
            Self::Glow => ScenePipeline::Glow,
            Self::PortalGlow => ScenePipeline::PortalGlow,
        }
    }

    // The variant that draws the same for a surface that hides all that lies
    // behind it, without a blend or a discard: a tile GPU then shades none of
    // its pixels that a nearer surface covers.
    pub(crate) fn opaque(self) -> Option<Self> {
        match self {
            Self::Plain => Some(Self::PlainOpaque),
            Self::Shadowed => Some(Self::ShadowedOpaque),
            _ => None,
        }
    }

    // Whether the variant adds its colour onto the page, hiding nothing.
    pub(crate) fn adds(self) -> bool {
        matches!(self, Self::Glow | Self::PortalGlow)
    }

    // The fixed pipeline's targets, with the shader's own entry points.
    pub(super) fn spec(self, samples: Multisample) -> PipelineSpec {
        let fragment = match self {
            Self::Plain | Self::Glow => "mesh_shaded_fs",
            Self::Shadowed => "mesh_shaded_shadowed_fs",
            Self::ShadowedSoft => "mesh_shaded_shadowed_soft_fs",
            Self::ShadowedSoftMasked => "mesh_shaded_shadowed_soft_masked_fs",
            Self::Portal | Self::PortalGlow => "mesh_shaded_portal_fs",
            Self::PlainOpaque => "mesh_shaded_opaque_fs",
            Self::ShadowedOpaque => "mesh_shaded_shadowed_opaque_fs",
        };
        let lit = self.lit().spec(samples);
        PipelineSpec {
            label: "Scene Shaded Surface Pipeline",
            entry_points: ("mesh_shaded_vs", fragment),
            color: match self {
                Self::PlainOpaque | Self::ShadowedOpaque => Some(Blend::Replace),
                _ => lit.color,
            },
            ..lit
        }
    }
}

/// Which of a volume shader's pipelines a draw takes.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum VolumeVariant {
    /// Draws the volumes of the scene's own space.
    Color,
    /// Draws only their depth, for the pass glass draws in.
    Depth,
    /// Draws volumes in a portal's space, inside its window.
    Portal,
    /// Draws only the depth of volumes in a portal's space, for the pass
    /// glass draws in.
    PortalDepth,
}

impl VolumeVariant {
    pub(super) fn spec(self, samples: Multisample) -> PipelineSpec {
        let (label, fragment, color, stencil) = match self {
            Self::Color => (
                "Scene Volume Pipeline",
                "mesh_volume_fs",
                Some(Blend::Over),
                Stencil::Ignored,
            ),
            Self::Depth => (
                "Scene Volume Depth Pipeline",
                "mesh_volume_fs",
                None,
                Stencil::Ignored,
            ),
            Self::Portal => (
                "Scene Portal Volume Pipeline",
                "mesh_volume_portal_fs",
                Some(Blend::Over),
                Stencil::Inside,
            ),
            Self::PortalDepth => (
                "Scene Portal Volume Depth Pipeline",
                "mesh_volume_portal_fs",
                None,
                Stencil::Inside,
            ),
        };
        PipelineSpec {
            label,
            entry_points: ("mesh_volume_vs", fragment),
            color,
            depth: Depth::Tested,
            stencil,
            samples,
        }
    }
}
