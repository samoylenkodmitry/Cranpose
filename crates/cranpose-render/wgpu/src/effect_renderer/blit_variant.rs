use super::{CompositeSampleMode, composite::CompositeMask};
use crate::render::PassDepth;

/// How a blit draws its layer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum BlitKind {
    // At any place and scale, as its uniforms say.
    Placed,
    // At its nearest texels, an instance of the draw of its texture.
    Texels,
    // The same through a rounded clip.
    RoundedTexels,
}

impl BlitKind {
    const ALL: [Self; 3] = [Self::Placed, Self::Texels, Self::RoundedTexels];

    // The kind of a layer that is sampled as `sample_mode` through `mask`.
    // WebGL has one kind alone, which saves its first layers the link of a
    // second program.
    pub(super) fn of(
        backend: wgpu::Backend,
        sample_mode: CompositeSampleMode,
        mask: CompositeMask,
    ) -> Self {
        if backend == wgpu::Backend::Gl || sample_mode != CompositeSampleMode::Nearest {
            return Self::Placed;
        }
        match mask {
            CompositeMask::None => Self::Texels,
            CompositeMask::Rounded => Self::RoundedTexels,
        }
    }
}

/// A blit's pipeline: what it does, and whether the pass it draws into has a
/// depth buffer that its opaque interiors fill first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct BlitVariant {
    pub(super) kind: BlitKind,
    pub(super) depth: PassDepth,
}

impl BlitVariant {
    pub(super) const COUNT: usize = BlitKind::ALL.len() * 2;

    pub(super) fn all() -> impl Iterator<Item = Self> {
        [PassDepth::Off, PassDepth::On]
            .into_iter()
            .flat_map(|depth| BlitKind::ALL.map(|kind| Self { kind, depth }))
    }

    pub(super) const fn index(self) -> usize {
        self.kind as usize + BlitKind::ALL.len() * self.depth.index()
    }
}
