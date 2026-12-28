use cranpose_ui_graphics::{GLASS_DISPERSION_OFF_FLAG, GLASS_PHYSICAL_REFRACTION_OFF_FLAG};

#[derive(Clone, Copy, Default, PartialEq, Eq, Hash, Debug)]
pub(crate) struct ShapeAblation {
    pub(crate) material: bool,
    pub(crate) fill: bool,
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Hash, Debug)]
pub(crate) struct GlassAblation {
    pub(crate) dispersion: bool,
    pub(crate) refraction: bool,
}

impl GlassAblation {
    pub(crate) fn forced_flags(self) -> impl Iterator<Item = &'static str> {
        [
            (self.dispersion, GLASS_DISPERSION_OFF_FLAG),
            (self.refraction, GLASS_PHYSICAL_REFRACTION_OFF_FLAG),
        ]
        .into_iter()
        .filter_map(|(on, flag)| on.then_some(flag))
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(crate) struct Ablation {
    pub(crate) stages: bool,
    pub(crate) glass: bool,
    pub(crate) blur: bool,
    pub(crate) substrates: bool,
    pub(crate) text: bool,
    pub(crate) shape: ShapeAblation,
    pub(crate) glass_flags: GlassAblation,
    // Fills draw whole under the opaque fills laid after them.
    pub(crate) occlusion_cut: bool,
    // Records join the newest draw alone.
    pub(crate) grouped_draws: bool,
    // Disables the scoped parallel plain_ops path on multi-core native hosts.
    #[cfg(not(any(target_arch = "wasm32", target_os = "zkvm")))]
    pub(crate) parallel_plain_ops: bool,
}

impl Ablation {
    pub(crate) fn current() -> Self {
        cranpose_core::DIAGNOSTICS
            .ablate
            .with(|value| value.map_or_else(Self::default, Self::parse))
    }

    fn parse(list: &str) -> Self {
        let mut ablation = Self::default();
        for name in list.split(',').map(str::trim) {
            match name {
                "stages" => ablation.stages = true,
                "glass" => ablation.glass = true,
                "blur" => ablation.blur = true,
                "substrates" => ablation.substrates = true,
                "text" => ablation.text = true,
                "shape" => ablation.shape.material = true,
                "shape_fill" => ablation.shape.fill = true,
                "glass_dispersion" => ablation.glass_flags.dispersion = true,
                "glass_refraction" => ablation.glass_flags.refraction = true,
                "occlusion_cut" => ablation.occlusion_cut = true,
                "grouped_draws" => ablation.grouped_draws = true,
                #[cfg(not(any(target_arch = "wasm32", target_os = "zkvm")))]
                "parallel_plain_ops" => ablation.parallel_plain_ops = true,
                _ => {}
            }
        }
        ablation
    }
}

#[cfg(test)]
#[path = "tests/ablation_tests.rs"]
mod tests;
