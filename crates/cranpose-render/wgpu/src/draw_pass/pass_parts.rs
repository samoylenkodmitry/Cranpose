use super::{PassScratch, batch::Batch};
use crate::{
    render::{GlyphDrawCmd, GpuRenderer, PassDepth},
    run_store::RunDrawCall,
};

// Apple's driver sorts the shapes of a whole pass by tile before it draws
// them. The buffer for this grows to the largest pass and stays while the app
// draws. The first picture of a page of 587,000 quads made it 77 MB on an
// M3 Pro and held the GPU for 12 ms; parts of 40,000 quads take 6 MB and 7 ms.
const PART_QUADS: usize = 40_000;

// Each part loads and stores the target again: a pass of 62,000 quads gained
// nothing from two parts.
const WHOLE_QUADS: usize = 100_000;

fn record_quads(draws: &[RunDrawCall]) -> usize {
    draws.iter().map(|draw| draw.records.len()).sum()
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "the parts of a pass lie in a module of their own"
)]
impl GpuRenderer {
    // The most quads a part of a pass over `batches` takes, or `None` for a
    // pass that goes to the GPU whole. The opaque interiors of a pass with a
    // depth buffer go down ahead of all its paint, so it stays whole.
    pub(super) fn part_quads(
        &self,
        batches: &[Batch],
        scratch: &PassScratch,
        depth: PassDepth,
    ) -> Option<usize> {
        if !self.copy_free.is_mapped() || depth.is_on() {
            return None;
        }
        let quads: usize = batches
            .iter()
            .map(|batch| self.batch_quads(batch, scratch))
            .sum();
        (quads > WHOLE_QUADS).then_some(PART_QUADS)
    }

    // How many of `batches` the next part draws, at `most` quads a part: one
    // at least.
    pub(super) fn part_len(
        &self,
        batches: &[Batch],
        scratch: &PassScratch,
        most: Option<usize>,
    ) -> usize {
        let Some(most) = most else {
            return batches.len();
        };
        let mut quads = 0;
        batches
            .iter()
            .position(|batch| {
                let before = quads;
                quads += self.batch_quads(batch, scratch);
                before > 0 && quads > most
            })
            .unwrap_or(batches.len())
    }

    // The quads of a batch whose number grows with the page.
    fn batch_quads(&self, batch: &Batch, scratch: &PassScratch) -> usize {
        match batch {
            Batch::Arena { paint, .. } => record_quads(&scratch.arena_draws[paint.clone()]),
            Batch::Glyphs { cmds: range, .. } => scratch.glyph_cmds[range.clone()]
                .iter()
                .map(GlyphDrawCmd::shared_quads)
                .sum(),
            Batch::RetainedShapes(index) => {
                let shapes = &scratch.retained_shapes[*index as usize];
                record_quads(&scratch.arena_draws[shapes.draws.clone()])
            }
            Batch::RetainedGlyphs(index) => {
                let glyphs = &scratch.retained_glyphs[*index as usize];
                self.resolve_retained(glyphs.source, &scratch.pending_retained)
                    .map_or(0, |chunk| {
                        chunk.glyph_draws[glyphs.draws.clone()]
                            .iter()
                            .map(|draw| draw.instances.len())
                            .sum()
                    })
            }
            Batch::StoreRun { .. }
            | Batch::Images { .. }
            | Batch::Shadows { .. }
            | Batch::Composite(..)
            | Batch::Shader(..)
            | Batch::Projective(..)
            | Batch::Instant(..) => 0,
        }
    }
}
