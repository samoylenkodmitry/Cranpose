// A glass that takes on another look, for a press or a new tint, needs another
// program. Until that one lands the glass draws with the programs that it drew
// last, so it keeps its look and only the new feature comes later.

use std::mem::discriminant;

use cranpose_core::NodeId;
use cranpose_ui_graphics::{RenderEffect, RuntimeShader};
use smallvec::SmallVec;

use super::{ShaderPipelineCache, slot::PipelineKey};

// A phone's screen holds about ten glasses, a tall window a few times as many.
// Past this many, a new one takes the place of the one that came first.
const KEPT: usize = 128;

// A program that this frame draws without, beside the one in its place.
type InPlace = (PipelineKey, PipelineKey);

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
    // Notes that `node` draws `effect` with the effect's own programs.
    pub(crate) fn note_drawn_by(&mut self, node: NodeId, effect: &RenderEffect) {
        let looks = &mut self.last_looks;
        let known = looks.place(node);
        if known.is_some_and(|place| looks.drawn[place].1.same_program(effect)) {
            return;
        }
        let look = (node, effect.clone());
        let place = known.unwrap_or_else(|| {
            let place = looks.next;
            looks.next = (place + 1) % KEPT;
            place
        });
        match looks.drawn.get_mut(place) {
            Some(drawn) => *drawn = look,
            None => looks.drawn.push(look),
        }
    }

    pub(crate) fn has_last_look(&self, node: NodeId) -> bool {
        self.last_looks.place(node).is_some()
    }

    // Whether `effect` of `node` draws this frame with the programs that the
    // node drew last, while its own compile. It takes all of them or none, so
    // a lens of several passes never mixes two looks. A program that already
    // stands in for another look of this frame gives none either.
    pub(crate) fn draw_in_last_look(&mut self, node: NodeId, effect: &RenderEffect) -> bool {
        let Some(place) = self.last_looks.place(node) else {
            return false;
        };
        let (mut drawn, mut wanted) = (SmallVec::new(), SmallVec::new());
        shaders(&self.last_looks.drawn[place].1, &mut drawn);
        shaders(effect, &mut wanted);
        if drawn.len() != wanted.len() {
            return false;
        }
        let mut pairs = SmallVec::<[InPlace; 4]>::new();
        for (drawn, shader) in drawn.iter().zip(&wanted) {
            let (last, own) = (self.key(drawn), self.key(shader));
            let mut taken = self.last_looks.programs.iter().chain(&pairs);
            if !keeps_look(drawn, shader)
                || !self.ready(last)
                || taken.any(|(other, stand_in)| *other == own && *stand_in != last)
            {
                return false;
            }
            if last != own {
                pairs.push((own, last));
            }
        }
        self.last_looks.programs.extend(pairs);
        true
    }
}

fn shaders<'a>(effect: &'a RenderEffect, found: &mut SmallVec<[&'a RuntimeShader; 4]>) {
    match effect {
        RenderEffect::Shader { shader } => found.push(shader),
        RenderEffect::Chain { first, second } => {
            shaders(first, found);
            shaders(second, found);
        }
        RenderEffect::Blur { .. } | RenderEffect::Offset { .. } => {}
    }
}

// A constant that only the drawn program fixes is a feature that the glass did
// not have. A constant that only the new program fixes is a uniform to the
// drawn one, so a feature that goes is gone at once. The drawn program finds
// each blurred copy of the backdrop by its place, so both read the same kinds.
fn keeps_look(drawn: &RuntimeShader, shader: &RuntimeShader) -> bool {
    let wanted = shader.overrides();
    let kinds = |shader: &RuntimeShader| -> SmallVec<[_; 4]> {
        shader.substrates().iter().map(discriminant).collect()
    };
    drawn.source_hash() == shader.source_hash()
        && drawn.specialization_exact()
        && shader.specialization_exact()
        && kinds(drawn) == kinds(shader)
        && drawn.overrides().iter().all(|(name, value)| {
            let place = wanted.binary_search_by(|(other, _)| (*other).cmp(name));
            place.map_or(true, |place| wanted[place].1.to_bits() == value.to_bits())
        })
}
