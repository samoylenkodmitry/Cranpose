// Where each build holds the browser's GPU process, a new screen shows whole
// after the sum of its builds. The looks of one glass text differ in what they
// fold, and a program with the features of several holds little more code than
// the largest of theirs. So the looks that wait share few programs, and each
// look's own program comes after them.

use cranpose_ui_graphics::RuntimeShader;

use super::{
    ShaderPipelineCache, StandIn, holds,
    slot::{PipelineKey, PipelineSlot},
    validation::program_code,
};
use crate::pipeline_compiler::CompileLane;

// A glass drawn in two stages has a program for each, with 21 KB of code at
// most. The program of a whole glass holds 31 KB or more. One for both kinds
// links longer by a sixth on a Huawei Mate 20 X, so the look of a stage waits
// for no other.
const STAGE_PROGRAM: usize = 24 * 1024;
// A frame that comes during a build waits for it. So a shared program holds a
// twentieth more code at most than the largest program of the looks that wait,
// which links in the same time.
const SHARED_GROWTH: usize = 20;

// A program that draws `looks` looks.
#[derive(Clone)]
pub(super) struct LookProgram {
    shader: RuntimeShader,
    code: usize,
    looks: usize,
}

impl LookProgram {
    fn of(look: &RuntimeShader) -> Option<Self> {
        Some(Self {
            shader: look.clone(),
            code: program_code(look)?,
            looks: 1,
        })
    }

    // This program with the features of `look` too, in `most` code at most.
    fn with(&self, look: &RuntimeShader, most: usize) -> Option<Self> {
        if look.source_hash() != self.shader.source_hash() {
            return None;
        }
        let mut shader = self.shader.clone();
        for &constant in self.shader.overrides() {
            if !holds(look.overrides(), constant) {
                shader.clear_override(constant.0);
            }
        }
        let code = program_code(&shader)?;
        (code <= most).then_some(Self {
            shader,
            code,
            looks: self.looks + 1,
        })
    }
}

// The programs that draw all of `looks`: each look, the largest first, joins the
// first program of its text that has room for it.
fn shared_programs(looks: &[LookProgram]) -> Vec<LookProgram> {
    let largest = |looks: &[&LookProgram]| (0..looks.len()).max_by_key(|&at| looks[at].code);
    let mut alone: Vec<_> = looks.iter().collect();
    let most = largest(&alone).map_or(0, |at| alone[at].code + alone[at].code / SHARED_GROWTH);
    let mut shared: Vec<LookProgram> = Vec::new();
    while let Some(at) = largest(&alone) {
        let look = alone.swap_remove(at);
        let joined = shared.iter_mut().find_map(|program| {
            let joined = program.with(&look.shader, most)?;
            Some((program, joined))
        });
        match joined {
            Some((program, joined)) => *program = joined,
            None => shared.push(look.clone()),
        }
    }
    shared
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "the looks that wait for a program in their file"
)]
impl ShaderPipelineCache {
    // Whether `key` waits for a program with other looks, which `shader` does
    // from now on when its own program draws a whole glass.
    pub(super) fn waits_with_others(
        &mut self,
        shader: &RuntimeShader,
        key: PipelineKey,
        lane: CompileLane,
    ) -> bool {
        if self.waits(key) {
            return true;
        }
        if lane != CompileLane::Demanded
            || !shader.specialization_exact()
            || self.comes_next(key)
            || !self.compiler.builds_hold_page(&self.factory.device)
        {
            return false;
        }
        let own = LookProgram::of(shader).filter(|own| own.code >= STAGE_PROGRAM);
        let waits = own.is_some();
        self.waiting.extend(own);
        waits
    }

    fn comes_next(&self, key: PipelineKey) -> bool {
        let slot = self.pipelines.get(&key);
        slot.is_some_and(PipelineSlot::comes_next)
    }

    pub(super) fn waits(&self, key: PipelineKey) -> bool {
        self.waiting
            .iter()
            .any(|look| self.key(&look.shader) == key)
    }

    // Asks for the programs of the looks that wait once every other program
    // that a frame misses was started: more looks may come until then.
    pub(crate) fn queue_waiting(&mut self) {
        if self.waiting.is_empty() || self.compiler.misses_programs() {
            return;
        }
        let mut looks = std::mem::take(&mut self.waiting);
        looks.retain(|look| !self.comes_next(self.key(&look.shader)));
        for program in shared_programs(&looks) {
            if program.looks > 1 {
                let key = self.key(&program.shader);
                self.request(&program.shader, key, CompileLane::Demanded);
                self.stand_ins.push(StandIn {
                    key,
                    constants: program.shader.overrides().to_vec(),
                });
            }
        }
        for LookProgram { shader, .. } in &looks {
            let key = self.key(shader);
            let lane = if self.stand_in_for(key, shader).is_some() {
                CompileLane::Covered
            } else {
                CompileLane::Demanded
            };
            self.request(shader, key, lane);
        }
    }
}
