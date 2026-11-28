use cranpose_ui_graphics::RuntimeShader;

use super::{RoundedCompositeMask, SubstrateRegions};

// Fills the renderer-reserved uniform slots of a runtime shader; see
// `RuntimeShader`'s slot table.
pub(super) struct ReservedShaderUniforms {
    pub(super) placement: [f32; 4],
    pub(super) layer_pixel_rect: [f32; 4],
    pub(super) source_region: Option<(f32, f32, f32, f32)>,
    pub(super) substrate_regions: SubstrateRegions,
    pub(super) mask: Option<RoundedCompositeMask>,
    pub(super) logical_size: Option<(f32, f32)>,
    pub(super) alpha: f32,
}

fn region_slot(region: Option<(f32, f32, f32, f32)>) -> [f32; 4] {
    let region = region.unwrap_or((0.0, 0.0, 0.0, 0.0));
    [region.0, region.1, region.2, region.3]
}

impl ReservedShaderUniforms {
    pub(super) fn write(&self, padded: &mut [f32; RuntimeShader::MAX_UNIFORMS]) {
        let (mask_rect, mask_radii) = self
            .mask
            .map_or(([0.0; 4], [0.0; 4]), |mask| (mask.rect, mask.radii));
        let logical = self.logical_size.unwrap_or((0.0, 0.0));
        for (slot, region) in RuntimeShader::SUBSTRATE_REGION_UNIFORMS
            .iter()
            .zip(self.substrate_regions)
        {
            padded[*slot..*slot + 4].copy_from_slice(&region_slot(region));
        }
        let slots = [
            (RuntimeShader::QUAD_PLACEMENT_UNIFORM, self.placement),
            (
                RuntimeShader::SOURCE_REGION_UNIFORM,
                region_slot(self.source_region),
            ),
            (RuntimeShader::MASK_RECT_UNIFORM, mask_rect),
            (RuntimeShader::MASK_RADII_UNIFORM, mask_radii),
            (RuntimeShader::EFFECT_RECT_UNIFORM, self.layer_pixel_rect),
            (
                RuntimeShader::LOGICAL_SIZE_UNIFORM,
                [logical.0, logical.1, self.alpha, 0.0],
            ),
        ];
        for (start, values) in slots {
            padded[start..start + 4].copy_from_slice(&values);
        }
    }
}
