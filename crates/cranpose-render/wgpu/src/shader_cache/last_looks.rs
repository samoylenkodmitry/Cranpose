// A glass that takes on another look, for a press or a new tint, needs another
// program. Until that one lands the glass draws with the programs that it drew
// last, so it keeps its look and only the new feature comes later.

use cranpose_core::NodeId;
use cranpose_ui_graphics::{RenderEffect, RuntimeShader};

use super::slot::PipelineKey;

// A page draws a few glasses at once. Past this many, the one drawn longest ago
// goes.
const KEPT: usize = 32;

#[derive(Default)]
pub(super) struct LastLooks {
    drawn: Vec<DrawnEffect>,
    frame: u64,
    // Each program that this frame draws without, beside the one in its place.
    programs: Vec<(PipelineKey, PipelineKey)>,
}

struct DrawnEffect {
    node: NodeId,
    frame: u64,
    effect: RenderEffect,
}

impl LastLooks {
    pub(super) fn end_frame(&mut self) {
        self.frame += 1;
        self.programs.clear();
    }

    pub(super) fn note(&mut self, node: NodeId, effect: &RenderEffect) {
        let frame = self.frame;
        if let Some(drawn) = self.drawn.iter_mut().find(|drawn| drawn.node == node) {
            drawn.frame = frame;
            if !every_shader_pair(&drawn.effect, effect, &mut same_program) {
                drawn.effect = effect.clone();
            }
            return;
        }
        let drawn = DrawnEffect {
            node,
            frame,
            effect: effect.clone(),
        };
        if self.drawn.len() < KEPT {
            self.drawn.push(drawn);
        } else if let Some(oldest) = self.drawn.iter_mut().min_by_key(|drawn| drawn.frame) {
            *oldest = drawn;
        }
    }

    // Draws `effect` of `node` this frame with the programs that the node drew
    // last. It takes all of them or none, so a lens of several passes never
    // mixes two looks. A program that already stands in for another look of
    // this frame gives none either.
    pub(super) fn draw(
        &mut self,
        node: NodeId,
        effect: &RenderEffect,
        program: impl Fn(&RuntimeShader) -> PipelineKey,
        ready: impl Fn(PipelineKey) -> bool,
    ) -> bool {
        let Some(drawn) = self.drawn.iter().find(|drawn| drawn.node == node) else {
            return false;
        };
        let before = self.programs.len();
        let programs = &mut self.programs;
        let draws = every_shader_pair(&drawn.effect, effect, &mut |drawn, shader| {
            let (last, wanted) = (program(drawn), program(shader));
            let taken = programs.iter().find(|(other, _)| *other == wanted);
            let free = taken.is_none_or(|(_, other)| *other == last);
            if last != wanted && taken.is_none() {
                programs.push((wanted, last));
            }
            free && keeps_look(drawn, shader) && ready(last)
        });
        if !draws {
            self.programs.truncate(before);
        }
        draws
    }

    // The program that draws in place of `wanted` this frame.
    pub(super) fn in_place_of(&self, wanted: PipelineKey) -> Option<PipelineKey> {
        self.programs
            .iter()
            .find(|(other, _)| *other == wanted)
            .map(|(_, last)| *last)
    }
}

// Whether `drawn` and `effect` have one shape and `test` holds for the shaders
// at each place of it.
fn every_shader_pair(
    drawn: &RenderEffect,
    effect: &RenderEffect,
    test: &mut dyn FnMut(&RuntimeShader, &RuntimeShader) -> bool,
) -> bool {
    match (drawn, effect) {
        (RenderEffect::Shader { shader: drawn }, RenderEffect::Shader { shader }) => {
            test(drawn, shader)
        }
        (
            RenderEffect::Chain {
                first: drawn_first,
                second: drawn_second,
            },
            RenderEffect::Chain { first, second },
        ) => {
            every_shader_pair(drawn_first, first, test)
                && every_shader_pair(drawn_second, second, test)
        }
        (RenderEffect::Blur { .. }, RenderEffect::Blur { .. })
        | (RenderEffect::Offset { .. }, RenderEffect::Offset { .. }) => true,
        _ => false,
    }
}

fn same_program(drawn: &RuntimeShader, shader: &RuntimeShader) -> bool {
    drawn.source_hash() == shader.source_hash() && drawn.overrides_hash() == shader.overrides_hash()
}

// A constant that only the drawn program fixes is a feature that the glass did
// not have. A constant that only the new program fixes is a uniform to the
// drawn one, so a feature that goes is gone at once. The drawn program finds
// each blurred copy of the backdrop by its place, so both read the same kinds.
fn keeps_look(drawn: &RuntimeShader, shader: &RuntimeShader) -> bool {
    let wanted = shader.overrides();
    let other = |name: &str| {
        let index = wanted.binary_search_by(|(other, _)| (*other).cmp(name));
        index.ok().and_then(|index| wanted.get(index))
    };
    let kinds = |shader: &RuntimeShader| shader.substrates().iter().map(std::mem::discriminant);
    drawn.source_hash() == shader.source_hash()
        && drawn.specialization_exact()
        && shader.specialization_exact()
        && kinds(drawn).eq(kinds(shader))
        && drawn.overrides().iter().all(|(name, value)| {
            other(name).is_none_or(|(_, wanted)| wanted.to_bits() == value.to_bits())
        })
}
