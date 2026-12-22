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
        self.build_first_screen_matched(records, sources);
        #[cfg(target_arch = "wasm32")]
        {
            self.seen_source_count = cranpose_ui_graphics::runtime_shader_registry::registered_runtime_shader_source_count();
            retain_unbuilt_records(&mut self.pending_first_screen, &self.pipelines, records);
        }
    }

    fn build_first_screen_matched(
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
        #[cfg(all(target_arch = "wasm32", feature = "gl-templates"))]
        if self.factory.backend == wgpu::Backend::Gl && self.forced_hash == 0 {
            self.build_first_screen_webgl_exact(records);
        }
    }

    #[cfg(target_arch = "wasm32")]
    pub(crate) fn has_pending_recorded_updates(&self) -> bool {
        (!self.pending_first_screen.is_empty() || !self.pending_recorded.is_empty())
            && cranpose_ui_graphics::runtime_shader_registry::registered_runtime_shader_source_count(
            ) != self.seen_source_count
    }

    #[cfg(target_arch = "wasm32")]
    pub(crate) fn flush_pending_recorded(&mut self, sources: &[&'static str]) {
        if self.pending_first_screen.is_empty() && self.pending_recorded.is_empty() {
            return;
        }
        let count =
            cranpose_ui_graphics::runtime_shader_registry::registered_runtime_shader_source_count();
        if count == self.seen_source_count {
            return;
        }
        self.seen_source_count = count;
        if !self.pending_first_screen.is_empty() {
            let pending = std::mem::take(&mut self.pending_first_screen);
            let refs: Vec<&ShaderPipelineRecord> = pending.iter().collect();
            self.build_first_screen_matched(&refs, sources);
            self.pending_first_screen = filter_unbuilt_records(pending, &self.pipelines);
        }
        if !self.pending_recorded.is_empty() {
            let pending = std::mem::take(&mut self.pending_recorded);
            let refs: Vec<&ShaderPipelineRecord> = pending.iter().collect();
            for (key, constants) in self.decode_records_slice(&refs, sources) {
                self.queue_warm_up(key, constants);
            }
            self.pending_recorded = filter_unbuilt_records(pending, &self.pipelines);
        }
    }

    #[cfg(all(target_arch = "wasm32", feature = "gl-templates"))]
    fn build_first_screen_webgl_exact(&mut self, records: &[&ShaderPipelineRecord]) {
        for &record in records {
            let key = super::PipelineKey {
                source: record.source,
                overrides: record.overrides,
                forced: 0,
            };
            if self.pipelines.contains_key(&key) {
                continue;
            }
            let Some(name) =
                cranpose_ui_graphics::framework_shaders::runtime_module_name(record.source, None)
            else {
                continue;
            };
            let constants: Vec<(&str, f64)> = record
                .constants
                .iter()
                .map(|(n, v)| (n.as_str(), *v))
                .collect();
            let entries = (crate::render::FULLSCREEN_VS, "effect_fs");
            let Some(program) = crate::first_screen_glsl::program(name, entries, &constants) else {
                continue;
            };
            let label = format!(
                "runtime-shader source={:016x} overrides={:016x} forced=0000000000000000 constants={}",
                key.source,
                key.overrides,
                constants.len(),
            );
            let color = wgpu::ColorTargetState {
                format: self.factory.format,
                blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            };
            let device = self.factory.device.clone();
            let pipeline_cache = self.factory.pipeline_cache.clone();
            let layout = self.factory.layout.clone();
            let backend = self.factory.backend;
            self.slot(key).for_draw(&self.recorder, backend, move || {
                let exact_module =
                    device.create_shader_module_glsl_templates(Some(name), program)?;
                Some(crate::shared_shader::create_fullscreen_strip_pipeline(
                    &device,
                    pipeline_cache.as_ref(),
                    &label,
                    "RuntimeShader Effect Pipeline",
                    &layout,
                    crate::shared_shader::StripStages {
                        vertex: (&exact_module, crate::render::FULLSCREEN_VS),
                        fragment: (&exact_module, "effect_fs"),
                        fragment_constants: &[],
                    },
                    (color, None),
                ))
            });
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
        #[cfg(target_arch = "wasm32")]
        {
            self.seen_source_count = cranpose_ui_graphics::runtime_shader_registry::registered_runtime_shader_source_count();
            retain_unbuilt_records(&mut self.pending_recorded, &self.pipelines, records);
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

#[cfg(target_arch = "wasm32")]
fn record_pipeline_key(record: &ShaderPipelineRecord) -> super::PipelineKey {
    super::PipelineKey {
        source: record.source,
        overrides: record.overrides,
        forced: 0,
    }
}

#[cfg(target_arch = "wasm32")]
fn retain_unbuilt_records(
    pending: &mut Vec<ShaderPipelineRecord>,
    built: &cranpose_ui_graphics::FxHashMap<super::PipelineKey, super::PipelineSlot>,
    records: &[&ShaderPipelineRecord],
) {
    for &record in records {
        if !built.contains_key(&record_pipeline_key(record))
            && !pending.iter().any(|existing| {
                existing.source == record.source && existing.overrides == record.overrides
            })
        {
            pending.push(record.clone());
        }
    }
}

#[cfg(target_arch = "wasm32")]
fn filter_unbuilt_records(
    pending: Vec<ShaderPipelineRecord>,
    built: &cranpose_ui_graphics::FxHashMap<super::PipelineKey, super::PipelineSlot>,
) -> Vec<ShaderPipelineRecord> {
    pending
        .into_iter()
        .filter(|record| !built.contains_key(&record_pipeline_key(record)))
        .collect()
}
