// What few children composite with: an effect, a backdrop or meshes. These
// lie in a list of their own in the child's bank, which the child names by
// its place there, so the children that have none stay small.

use cranpose_ui_graphics::RenderEffect;

use super::MeshChildren;

#[derive(Default)]
pub(crate) struct ChildExtras {
    pub(crate) effect: Option<RenderEffect>,
    pub(crate) backdrop: Option<RenderEffect>,
    pub(crate) backdrop_alpha: f32,
    // For a mesh surface in a scene: its meshes, its owner first, in the
    // scene's 3D pass in place of a composite; `None` for a flat layer.
    pub(crate) mesh: Option<MeshChildren>,
}

impl ChildExtras {
    pub(crate) fn is_empty(&self) -> bool {
        self.effect.is_none() && self.backdrop.is_none() && self.mesh.is_none()
    }

    // The backdrop through which the child reads what lies beneath it, and
    // the alpha it draws that at.
    pub(crate) fn backdrop_read(&self) -> Option<(&RenderEffect, f32)> {
        let backdrop = self
            .backdrop
            .as_ref()
            .filter(|_| self.backdrop_alpha != 0.0)?;
        Some((backdrop, self.backdrop_alpha))
    }
}

// A child's place in its bank's list of extras. It holds for one frame's
// scenes, as the bank's lists do.
#[derive(Clone, Copy)]
pub(crate) struct ExtrasIndex(u32);

impl ExtrasIndex {
    pub(crate) fn at(index: usize) -> Self {
        Self(u32::try_from(index).expect("a bank holds fewer than 2^32 extras"))
    }

    #[inline]
    pub(crate) fn index(self) -> usize {
        self.0 as usize
    }
}
