// Where each build holds the browser's GPU process, a new screen shows whole
// after the sum of its builds. The looks of one glass text differ in what they
// fold, so one program with every feature of the looks that wait draws them
// all, and each look's own program comes after it.

use cranpose_ui_graphics::{RuntimeShader, runtime_shader_overrides_hash};

use super::{ShaderPipelineCache, StandIn, holds, slot::PipelineKey};
use crate::pipeline_compiler::CompileLane;

type Constants = Vec<(&'static str, f64)>;

// The looks that this frame could not draw, whose programs no frame asked for
// before.
#[derive(Default)]
pub(super) struct WaitingLooks(Vec<(PipelineKey, Constants)>);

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
            self.note_waiting(key, shader);
        }
        waits
    }

    fn note_waiting(&mut self, key: PipelineKey, shader: &RuntimeShader) {
        if self.waiting.0.iter().all(|(other, _)| *other != key) {
            self.ensure_source(key.source, shader.source(), shader.precompiled().cloned());
            self.waiting.0.push((key, shader.overrides().to_vec()));
        }
    }

    // Asks for the programs of the looks that the frame could not draw.
    pub(crate) fn queue_waiting(&mut self) {
        let mut waiting = std::mem::take(&mut self.waiting.0);
        while let Some((first, _)) = waiting.first() {
            let source = first.general();
            let (looks, others): (Vec<_>, Vec<_>) =
                (waiting.into_iter()).partition(|(key, _)| key.general() == source);
            waiting = others;
            let lane = if self.share(source, &looks) {
                CompileLane::Covered
            } else {
                CompileLane::Demanded
            };
            for (key, constants) in looks {
                if !self.pipelines.contains_key(&key) {
                    self.queue_program(key, constants, lane);
                }
            }
        }
    }

    // Whether one program draws all of `looks` until their own land.
    fn share(&mut self, source: PipelineKey, looks: &[(PipelineKey, Constants)]) -> bool {
        let [(_, first), others @ ..] = looks else {
            return false;
        };
        let mut constants = first.clone();
        constants.retain(|&shared| others.iter().all(|(_, look)| holds(look, shared)));
        if others.is_empty() || constants.is_empty() {
            return false;
        }
        let key = PipelineKey {
            overrides: runtime_shader_overrides_hash(constants.iter().copied()),
            ..source
        };
        self.queue_program(key, constants.clone(), CompileLane::StandIn);
        self.stand_ins.push(StandIn { key, constants });
        true
    }

    fn queue_program(&mut self, key: PipelineKey, constants: Constants, lane: CompileLane) {
        let job = self.source_job(key, constants);
        self.queue_job(key, lane, move || job.build());
    }
}
