// Where each build holds the browser's GPU process, a new screen shows whole
// after the sum of its builds. The looks of one glass text differ in what they
// fold, and a program with the features of several holds little more code than
// the largest of theirs. So the looks that wait share few programs, and each
// look's own program comes after them.

use std::cmp::Reverse;

use cranpose_ui_graphics::RuntimeShader;

use super::{
    ShaderPipelineCache, StandIn, holds,
    slot::{PipelineKey, PipelineSlot},
    validation::{has_templates, program_code},
};
use crate::pipeline_compiler::CompileLane;

// A frame waits as long as one build takes. So a shared program holds an eighth
// more code at most than the largest program of the looks that wait.
const SHARED_GROWTH: usize = 8;

struct SharedProgram {
    shader: RuntimeShader,
    code: usize,
    looks: usize,
}

impl SharedProgram {
    fn of(look: &RuntimeShader) -> Option<Self> {
        Some(Self {
            shader: look.clone(),
            code: program_code(look)?,
            looks: 1,
        })
    }

    // This program with the features of `look` too, in `most` code at most.
    fn with(&self, look: &RuntimeShader, most: usize) -> Option<Self> {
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

// The programs that draw the `looks` of one text: each look, the largest
// first, joins the first program that has room for it.
fn shared_programs(looks: &[RuntimeShader]) -> Vec<SharedProgram> {
    let mut alone: Vec<_> = looks.iter().filter_map(SharedProgram::of).collect();
    alone.sort_by_key(|program| Reverse(program.code));
    let largest = alone.first().map_or(0, |program| program.code);
    let most = largest + largest / SHARED_GROWTH;
    let mut shared: Vec<SharedProgram> = Vec::new();
    for look in alone {
        let joined = shared.iter_mut().find_map(|program| {
            let joined = program.with(&look.shader, most)?;
            Some((program, joined))
        });
        match joined {
            Some((program, joined)) => *program = joined,
            None => shared.push(look),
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
    // from now on when its own program would hold the page.
    pub(super) fn waits_with_others(
        &mut self,
        shader: &RuntimeShader,
        key: PipelineKey,
        lane: CompileLane,
    ) -> bool {
        if self.waits(key) {
            return true;
        }
        let waits = lane == CompileLane::Demanded
            && shader.specialization_exact()
            && !self.comes_next(key)
            && self.compiler.builds_hold_page(&self.factory.device)
            && has_templates(shader);
        if waits {
            self.waiting.push(shader.clone());
        }
        waits
    }

    fn comes_next(&self, key: PipelineKey) -> bool {
        let slot = self.pipelines.get(&key);
        slot.is_some_and(PipelineSlot::comes_next)
    }

    pub(super) fn waits(&self, key: PipelineKey) -> bool {
        self.waiting.iter().any(|look| self.key(look) == key)
    }

    // Asks for the programs of the looks that wait once every other program
    // that a frame misses was started: more looks may come until then.
    pub(crate) fn queue_waiting(&mut self) {
        if self.waiting.is_empty() || self.compiler.misses_programs() {
            return;
        }
        let mut waiting = std::mem::take(&mut self.waiting);
        waiting.retain(|look| !self.comes_next(self.key(look)));
        while let Some(source) = waiting.first().map(RuntimeShader::source_hash) {
            let (looks, others) = waiting
                .into_iter()
                .partition(|look| look.source_hash() == source);
            waiting = others;
            self.queue_looks(looks);
        }
    }

    fn queue_looks(&mut self, looks: Vec<RuntimeShader>) {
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
        for look in &looks {
            let key = self.key(look);
            let lane = if self.stand_in_for(key, look).is_some() {
                CompileLane::Covered
            } else {
                CompileLane::Demanded
            };
            self.request(look, key, lane);
        }
    }
}
