use cranpose_ui_graphics::{MAX_SUBSTRATES, RuntimeShader, SubstrateSpec, TileMode};

use super::{
    BlurInput, BlurRegion, BlurSpec, CaptureSubstrates, SubstrateAverage, SubstrateRegion,
    SubstrateRegions,
};

// The substrates of a shader outside a stage's atlas, stacked below its
// source in a texture of their own.
pub(super) struct ChainedSubstrates {
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) regions: SubstrateRegions,
    pub(super) blurs: smallvec::SmallVec<[BlurRegion; MAX_SUBSTRATES]>,
    pub(super) averages: smallvec::SmallVec<[SubstrateRegion; MAX_SUBSTRATES]>,
}

impl ChainedSubstrates {
    pub(super) fn new(shader: &RuntimeShader, width: u32, height: u32) -> Self {
        let mut layout = Self {
            width,
            height,
            regions: [None; MAX_SUBSTRATES],
            blurs: smallvec::SmallVec::new(),
            averages: smallvec::SmallVec::new(),
        };
        let substrates = CaptureSubstrates::new(shader.substrates(), None, (width, height));
        let source = (0, 0, width, height);
        for (index, (spec, sizes)) in substrates.iter().enumerate() {
            let scratch = (0, layout.height, sizes.scratch.0, sizes.scratch.1);
            let dest = (0, layout.height, sizes.picture.0, sizes.picture.1);
            layout.regions[index] = Some((
                0.0,
                layout.height as f32,
                sizes.picture.0 as f32,
                sizes.picture.1 as f32,
            ));
            layout.height += sizes.scratch.1;
            let average = match spec {
                SubstrateSpec::Blur { radius_px } | SubstrateSpec::WideBlur { radius_px } => {
                    let input = match (spec, layout.blurs.first()) {
                        (SubstrateSpec::WideBlur { .. }, Some(first)) => {
                            BlurInput::AverageOf(first.scratch)
                        }
                        (_, Some(_)) => BlurInput::Source,
                        (_, None) => {
                            BlurInput::shared_with(substrates.iter().map(|(spec, _)| spec))
                        }
                    };
                    layout.blurs.push(BlurRegion {
                        source,
                        scratch,
                        dest,
                        blur: BlurSpec::uniform(radius_px, TileMode::Clamp),
                        read: None,
                        input,
                    });
                    continue;
                }
                SubstrateSpec::Average { block } => SubstrateAverage::Block(block),
                SubstrateSpec::Mean => SubstrateAverage::Mean,
            };
            layout.averages.push(SubstrateRegion {
                source,
                scratch,
                dest,
                read: None,
                average,
            });
        }
        layout
    }

    pub(super) fn passes(&self) -> u32 {
        let blurs = !self.blurs.is_empty();
        let means = self
            .averages
            .iter()
            .any(|s| matches!(s.average, SubstrateAverage::Mean));
        2 * u32::from(blurs)
            + 2 * u32::from(means && !blurs)
            + u32::from(
                self.averages
                    .iter()
                    .any(|s| matches!(s.average, SubstrateAverage::Block(_)))
                    || self.blurs.iter().any(|blur| blur.average_block() > 1),
            )
    }
}
