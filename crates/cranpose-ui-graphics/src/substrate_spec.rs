/// The most substrates one shader may declare.
pub const MAX_SUBSTRATES: usize = 3;

/// A low-frequency copy of a shader's source the renderer packs beside it
/// and hands the shader through a reserved substrate region slot.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SubstrateSpec {
    /// The componentwise source mean over the layer's bounds, stored in one texel.
    /// Filter padding is excluded; bounds are clipped to the capture and rounded
    /// outward to texels. The renderer averages rows and then columns in its
    /// render-target format. A capture outside the layer uses its complete source.
    Mean,
    /// The source averaged in blocks of `block` x `block` texels, one
    /// substrate texel per block.
    Average {
        /// Side length of a block, in texels.
        block: u32,
    },
    /// The source blurred by a Gaussian of `radius_px` device pixels, kept
    /// at the blur's scratch resolution.
    Blur {
        /// Blur radius of the Gaussian, in device pixels.
        radius_px: f32,
    },
    /// The source blurred by a second Gaussian, far wider than the blur beside
    /// it: the one that the effect runs before the shader, or the first one
    /// that the shader declares. The renderer makes the second blur from the
    /// averaged picture that it keeps for the first, so it reads no source
    /// texel again. The result has a quarter of that picture's size along each
    /// axis. Its kernel ends 32 texels of that picture from its middle. With no
    /// blur beside it, or less than four times as wide, this is a
    /// [`SubstrateSpec::Blur`].
    WideBlur {
        /// Blur radius of the Gaussian, in device pixels.
        radius_px: f32,
    },
    /// A second Gaussian, far wider than the blurs before it in the list, that
    /// the renderer mixes into them. The shader reads it in those blurs and gets
    /// no region of its own for it. The renderer makes it from the averaged
    /// picture that it keeps for the first blur, in the passes that blur: it
    /// reads no source texel again and adds no pass. Its kernel ends 32 texels
    /// of that picture from its middle along x.
    Tail {
        /// Blur radius of the Gaussian, in device pixels.
        radius_px: f32,
        /// The share of it in the mix with the first blur, from 0 to 1. A blur
        /// after the first takes the part of the share that its radius has of
        /// the first one's.
        share: f32,
        /// How far each channel of the mix with the first blur moves to the
        /// second Gaussian where that is lighter, from 0 to 1.
        lighten: f32,
    },
}

impl SubstrateSpec {
    pub(crate) fn same_bits(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Mean, Self::Mean) => true,
            (Self::Average { block: a }, Self::Average { block: b }) => a == b,
            (Self::Blur { radius_px: a }, Self::Blur { radius_px: b })
            | (Self::WideBlur { radius_px: a }, Self::WideBlur { radius_px: b }) => {
                a.to_bits() == b.to_bits()
            }
            (
                Self::Tail {
                    radius_px: a,
                    share: b,
                    lighten: c,
                },
                Self::Tail {
                    radius_px: d,
                    share: e,
                    lighten: f,
                },
            ) => [a, b, c].map(|value| value.to_bits()) == [d, e, f].map(|value| value.to_bits()),
            _ => false,
        }
    }

    pub(crate) fn hash_bits<H: std::hash::Hasher>(&self, state: &mut H) {
        use std::hash::Hash;
        match self {
            Self::Mean => 2u8.hash(state),
            Self::Average { block } => {
                0u8.hash(state);
                block.hash(state);
            }
            Self::Blur { radius_px } => {
                1u8.hash(state);
                radius_px.to_bits().hash(state);
            }
            Self::WideBlur { radius_px } => {
                3u8.hash(state);
                radius_px.to_bits().hash(state);
            }
            Self::Tail {
                radius_px,
                share,
                lighten,
            } => {
                4u8.hash(state);
                [radius_px, share, lighten]
                    .map(|value| value.to_bits())
                    .hash(state);
            }
        }
    }
}
