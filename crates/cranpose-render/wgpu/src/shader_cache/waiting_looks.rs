// Where each build holds the browser's GPU process, a new screen shows whole
// after the sum of its builds. The looks of one glass text differ in what they
// fold, so one program with every feature of the looks that wait draws them
// all, and each look's own program comes after it.

use cranpose_ui_graphics::RuntimeShader;

use super::{ShaderPipelineCache, StandIn, holds, slot::PipelineKey};
use crate::pipeline_compiler::CompileLane;

#[expect(
    clippy::multiple_inherent_impl,
    reason = "the looks that wait for a program in their file"
)]
impl ShaderPipelineCache {
    // Whether the frame's end asks for the program of `key`, together with
    // those of the other looks that wait.
    pub(super) fn waits_with_others(
        &mut self,
        shader: &RuntimeShader,
        key: PipelineKey,
        lane: CompileLane,
    ) -> bool {
        let waits = lane == CompileLane::Demanded
            && shader.specialization_exact()
            && !self.pipelines.contains_key(&key)
            && self.compiler.builds_hold_page(&self.factory.device);
        if waits {
            self.waiting.push(shader.clone());
        }
        waits
    }

    // Asks for the programs of the looks that the frame could not draw.
    pub(crate) fn queue_waiting(&mut self) {
        let waiting = std::mem::take(&mut self.waiting);
        let same_text =
            |one: &RuntimeShader, other: &RuntimeShader| one.source_hash() == other.source_hash();
        for (index, look) in waiting.iter().enumerate() {
            let (before, others) = waiting.split_at(index);
            if !before.iter().any(|earlier| same_text(earlier, look)) {
                self.share(look, others.iter().filter(|other| same_text(other, look)));
            }
            let key = self.key(look);
            let lane = if self.stand_in_for(key, look).is_some() {
                CompileLane::Covered
            } else {
                CompileLane::Demanded
            };
            self.request(look, key, lane);
        }
    }

    // Asks for one program that draws `first` and the `others`, unless they are
    // one look or have no constant in common.
    fn share<'a>(
        &mut self,
        first: &RuntimeShader,
        others: impl Iterator<Item = &'a RuntimeShader> + Clone,
    ) {
        let mut shared = first.clone();
        for &constant in first.overrides() {
            if !others
                .clone()
                .all(|other| holds(other.overrides(), constant))
            {
                shared.clear_override(constant.0);
            }
        }
        let key = self.key(&shared);
        if key.is_general() || others.clone().all(|other| self.key(other) == key) {
            return;
        }
        self.request(&shared, key, CompileLane::StandIn);
        self.stand_ins.push(StandIn {
            key,
            constants: shared.overrides().to_vec(),
        });
    }
}
