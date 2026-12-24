use super::{CompositeVariant, composite::CompositeMask};

// What sets a projective blit's pipeline apart beside its blend: whether it
// blends the surface's own texels, whether it cuts the layer's rounded clip,
// and whether its pass has a depth buffer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ProjectiveVariant {
    pub(super) composite: CompositeVariant,
    pub(super) mask: CompositeMask,
}

impl ProjectiveVariant {
    pub(super) const COUNT: usize = 2 * CompositeVariant::COUNT;

    pub(super) fn all() -> impl Iterator<Item = Self> {
        [CompositeMask::None, CompositeMask::Rounded]
            .into_iter()
            .flat_map(|mask| CompositeVariant::ALL.map(|composite| Self { composite, mask }))
    }

    pub(super) const fn index(self) -> usize {
        let masked = match self.mask {
            CompositeMask::None => 0,
            CompositeMask::Rounded => CompositeVariant::COUNT,
        };
        self.composite.index() + masked
    }

    // The override constants of its fragment stage.
    pub(super) fn constants(self) -> [(&'static str, f64); 2] {
        let value = |set: bool| if set { 1.0 } else { 0.0 };
        let rounded = matches!(self.mask, CompositeMask::Rounded);
        [
            ("PROJECTIVE_TEXELS", value(self.composite.sampling)),
            ("PROJECTIVE_ROUNDED", value(rounded)),
        ]
    }
}
