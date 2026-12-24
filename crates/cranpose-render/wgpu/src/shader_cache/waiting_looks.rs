// Where each build holds the browser's GPU process, a new screen shows whole
// after the sum of its builds. The looks of one glass text differ in what they
// fold, and a program with the features of several holds little more code than
// the largest of theirs. So the looks that wait share few programs, and each
// look's own program comes after them.

use cranpose_ui_graphics::{
    GLASS_CONTENT_MASK_OVERRIDE, GLASS_OPTICAL_STAGE_OVERRIDE, RuntimeShader,
    look_program::{LookProgram, shared_programs},
};

use super::{
    ShaderPipelineCache, StandIn,
    slot::{PipelineKey, PipelineSlot},
    validation::program_code,
};
use crate::pipeline_compiler::CompileLane;

// The program of a stage of a glass and the one of the mask of its content are
// smaller than the program of a whole glass. One program for a stage and a whole
// glass links longer by a sixth on a Huawei Mate 20 X, so these looks wait for
// no other.
fn draws_part(shader: &RuntimeShader) -> bool {
    let parts = [GLASS_OPTICAL_STAGE_OVERRIDE, GLASS_CONTENT_MASK_OVERRIDE];
    let mut overrides = shader.overrides().iter();
    overrides.any(|(name, value)| parts.contains(name) && *value > 0.0)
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
            || draws_part(shader)
            || self.comes_next(key)
            || !self.compiler.builds_hold_page(&self.factory.device)
        {
            return false;
        }
        let Some(code) = program_code(shader) else {
            return false;
        };
        let shader = shader.clone();
        self.waiting.push(LookProgram { shader, code });
        true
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
        // The records of an earlier start come after the first frame.
        looks.retain(|look| !self.comes_next(self.key(&look.shader)));
        for program in shared_programs(&looks, program_code) {
            let key = self.key(&program);
            self.request(&program, key, CompileLane::Demanded);
            self.stand_ins.push(StandIn {
                key,
                constants: program.overrides().to_vec(),
            });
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
