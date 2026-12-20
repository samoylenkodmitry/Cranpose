#[cfg(not(target_arch = "wasm32"))]
use cranpose_ui_graphics::runtime_shader_overrides_hash;

use super::ShaderPipelineCache;
#[cfg(not(target_arch = "wasm32"))]
use super::{StandIn, holds};
use crate::{pipeline_compiler::PipelineCompiler, pipeline_records::ShaderPipelineRecord};

#[expect(
    clippy::multiple_inherent_impl,
    reason = "first-screen warm-up lives in its own module"
)]
impl ShaderPipelineCache {
    // Builds recorded first-screen framework shader pipelines ahead of Frame 0
    // (on WebGPU via `createRenderPipelineAsync`, on WebGL via GLSL templates).
    #[inline(never)]
    pub(crate) fn build_first_screen_ahead(
        &mut self,
        records: &[&ShaderPipelineRecord],
        sources: &[&'static str],
    ) {
        for (key, constants) in self.decode_recorded_sources_slice(records, sources) {
            if self.pipelines.contains_key(&key) {
                continue;
            }
            let job = self.source_job(key, constants);
            self.slot(key)
                .for_draw(&self.recorder, self.factory.backend, || job.build());
        }
    }

    // Queues on the warm-up lane every recorded framework shader pipeline.
    pub(crate) fn warm_up_compiler(&self) -> &PipelineCompiler {
        &self.compiler
    }

    #[inline(never)]
    pub(crate) fn warm_recorded(
        &mut self,
        records: &[&ShaderPipelineRecord],
        sources: &[&'static str],
    ) {
        for (key, constants) in self.decode_records_slice(records, sources) {
            self.queue_warm_up(key, constants);
        }
    }

    // First-screen pipelines behind a shared stand-in per source when materials share exact folds.
    // Returns whether any recorded first-screen shader was not matched by framework sources
    // (for example, an app-supplied `RuntimeShader` only known once Frame 0 runs).
    #[cfg(not(target_arch = "wasm32"))]
    #[inline(never)]
    pub(crate) fn warm_first_screen(
        &mut self,
        records: &[&ShaderPipelineRecord],
        sources: &[&'static str],
    ) -> bool {
        let recorded = self.decode_records_slice(records, sources);
        let has_unwarmed = recorded.len() < records.len();
        // What the driver cache holds builds in milliseconds: no stand-in.
        let (cached, recorded): (Vec<_>, Vec<_>) =
            recorded.into_iter().partition(|(key, _)| self.cached(*key));
        for (key, constants) in cached {
            self.queue_warm_up(key, constants);
        }
        let mut groups: Vec<(StandIn, usize)> = Vec::new();
        for (key, constants) in &recorded {
            match groups
                .iter_mut()
                .find(|(group, _)| group.key == key.general())
            {
                Some((group, members)) => {
                    group.constants.retain(|&shared| holds(constants, shared));
                    *members += 1;
                }
                None => groups.push((
                    StandIn {
                        key: key.general(),
                        constants: constants.clone(),
                    },
                    1,
                )),
            }
        }
        for (mut stand_in, members) in groups {
            if members < 2 || stand_in.constants.is_empty() {
                continue;
            }
            stand_in.key.overrides =
                runtime_shader_overrides_hash(stand_in.constants.iter().copied());
            self.queue_warm_up_with(stand_in.key, stand_in.constants.clone(), None);
            self.stand_ins.push(stand_in);
        }
        for (key, constants) in recorded {
            let covered = self.stand_ins.iter().any(|stand_in| {
                stand_in.key.general() == key.general()
                    && stand_in
                        .constants
                        .iter()
                        .all(|&shared| holds(&constants, shared))
            });
            if covered {
                self.after_first_frame.push((key, constants));
            } else {
                self.queue_warm_up(key, constants);
            }
        }
        has_unwarmed
    }

    /// Trusts the loaded driver cache with the pipelines `records` names,
    /// which this build's launches drew: their draws build them in the frame.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn trust_cached<'a>(
        &mut self,
        records: impl IntoIterator<Item = &'a ShaderPipelineRecord>,
    ) {
        self.cached.extend(
            records
                .into_iter()
                .map(|record| (record.source, record.overrides)),
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn has_cached_shaders(&self) -> bool {
        !self.cached.is_empty()
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn queue_after_first_frame(&mut self) {
        for (key, constants) in std::mem::take(&mut self.after_first_frame) {
            self.queue_warm_up(key, constants);
        }
    }
}
