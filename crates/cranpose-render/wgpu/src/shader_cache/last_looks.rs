// A glass that takes on another look, for a press or a new tint, needs another
// program. Until that one lands the glass draws with the programs that it drew
// last, so it keeps its look and only the new feature comes later.

use std::mem::{Discriminant, discriminant};

use cranpose_core::NodeId;
use cranpose_ui_graphics::{RenderEffect, RuntimeShader, SubstrateSpec};

use super::{ShaderPipelineCache, slot::PipelineKey};

// A phone's screen holds about ten glasses, a tall window a few times as many.
// Past this many, a new one takes the place of the one that came first.
const KEPT: usize = 128;

// A program that this frame draws without, beside the one in its place.
type InPlace = (PipelineKey, PipelineKey);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum LastLook {
    // The node drew the same programs.
    Same,
    // It drew other programs, which draw the effect without its new features.
    Covers,
    Unfit,
}

#[derive(Default)]
pub(super) struct LastLooks {
    drawn: Vec<(NodeId, RenderEffect)>,
    next: usize,
    programs: Vec<InPlace>,
}

impl LastLooks {
    pub(super) fn end_frame(&mut self) {
        self.programs.clear();
    }

    fn place(&self, node: NodeId) -> Option<usize> {
        self.drawn.iter().position(|(other, _)| *other == node)
    }

    // The program that draws in place of `wanted` this frame.
    pub(super) fn in_place_of(&self, wanted: PipelineKey) -> Option<PipelineKey> {
        let mut programs = self.programs.iter();
        let found = programs.find(|(other, _)| *other == wanted);
        found.map(|(_, last)| *last)
    }
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "the last looks of the glasses in their file"
)]
impl ShaderPipelineCache {
    // How the look that `node` drew last serves a frame that draws `effect`.
    pub(crate) fn last_look(&self, node: NodeId, effect: &RenderEffect) -> LastLook {
        let looks = &self.last_looks;
        let Some(place) = looks.place(node) else {
            return LastLook::Unfit;
        };
        let drawn = &looks.drawn[place].1;
        if drawn.same_program(effect) {
            return LastLook::Same;
        }
        // It covers all of the shaders or none, so a lens of several passes
        // never mixes two looks.
        for at in 0.. {
            match (shader_at(drawn, at), shader_at(effect, at)) {
                (None, None) => break,
                (Some(drawn), Some(shader)) if self.covers(drawn, shader) => {}
                _ => return LastLook::Unfit,
            }
        }
        LastLook::Covers
    }

    // A program that already stands in for another look of this frame does not.
    fn covers(&self, drawn: &RuntimeShader, shader: &RuntimeShader) -> bool {
        let (last, own) = (self.key(drawn), self.key(shader));
        keeps_look(drawn, shader)
            && self.ready(last)
            && self
                .last_looks
                .in_place_of(own)
                .is_none_or(|stand_in| stand_in == last)
    }

    // Whether another program draws `shader` this frame.
    pub(crate) fn draws_in_last_look(&self, shader: &RuntimeShader) -> bool {
        self.last_looks.in_place_of(self.key(shader)).is_some()
    }

    // Notes that `node` draws `effect` with the effect's own programs.
    pub(crate) fn note_drawn_by(&mut self, node: NodeId, effect: &RenderEffect) {
        let looks = &mut self.last_looks;
        let look = (node, effect.clone());
        let place = looks.place(node).unwrap_or_else(|| {
            let place = looks.next;
            looks.next = (place + 1) % KEPT;
            place
        });
        match looks.drawn.get_mut(place) {
            Some(drawn) => *drawn = look,
            None => looks.drawn.push(look),
        }
    }

    // `effect` of `node` draws this frame with the programs that the node drew
    // last, which cover it.
    pub(crate) fn draw_in_last_look(&mut self, node: NodeId, effect: &RenderEffect) {
        let Some(place) = self.last_looks.place(node) else {
            return;
        };
        for at in 0.. {
            let drawn = shader_at(&self.last_looks.drawn[place].1, at);
            let Some((drawn, shader)) = drawn.zip(shader_at(effect, at)) else {
                return;
            };
            let (own, last) = (self.key(shader), self.key(drawn));
            if own != last {
                self.last_looks.programs.push((own, last));
            }
        }
    }
}

// The shader of `effect` that `at` others come before.
fn shader_at(effect: &RenderEffect, at: usize) -> Option<&RuntimeShader> {
    fn find<'a>(effect: &'a RenderEffect, before: &mut usize) -> Option<&'a RuntimeShader> {
        match effect {
            RenderEffect::Shader { shader } => match before.checked_sub(1) {
                Some(fewer) => {
                    *before = fewer;
                    None
                }
                None => Some(shader),
            },
            RenderEffect::Chain { first, second } => {
                find(first, before).or_else(|| find(second, before))
            }
            RenderEffect::Blur { .. } | RenderEffect::Offset { .. } => None,
        }
    }
    find(effect, &mut { at })
}

fn kinds(shader: &RuntimeShader) -> impl Iterator<Item = Discriminant<SubstrateSpec>> {
    shader.substrates().iter().map(discriminant)
}

// A constant that only the drawn program fixes is a feature that the glass did
// not have. A constant that only the new program fixes is a uniform to the
// drawn one, so a feature that goes is gone at once. The drawn program finds
// each blurred copy of the backdrop by its place, so both read the same kinds.
fn keeps_look(drawn: &RuntimeShader, shader: &RuntimeShader) -> bool {
    let wanted = shader.overrides();
    drawn.source_hash() == shader.source_hash()
        && drawn.specialization_exact()
        && shader.specialization_exact()
        && kinds(drawn).eq(kinds(shader))
        && drawn.overrides().iter().all(|(name, value)| {
            let place = wanted.binary_search_by(|(other, _)| (*other).cmp(name));
            place.map_or(true, |place| wanted[place].1.to_bits() == value.to_bits())
        })
}
