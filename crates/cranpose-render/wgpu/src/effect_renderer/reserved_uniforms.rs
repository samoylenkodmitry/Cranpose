use cranpose_ui_graphics::{MAX_SUBSTRATES, RuntimeShader};

use super::{RoundedCompositeMask, SubstrateRegions};

// The renderer-reserved uniform slots of a runtime shader; see
// `RuntimeShader`'s slot table.
pub(super) struct ReservedShaderUniforms {
    pub(super) placement: [f32; 4],
    pub(super) layer_pixel_rect: [f32; 4],
    pub(super) source_region: Option<(f32, f32, f32, f32)>,
    pub(super) substrate_regions: SubstrateRegions,
    pub(super) mask: Option<RoundedCompositeMask>,
    pub(super) logical_size: Option<(f32, f32)>,
    pub(super) alpha: f32,
    pub(super) input_size: (f32, f32),
}

fn region_slot(region: Option<(f32, f32, f32, f32)>) -> [f32; 4] {
    let region = region.unwrap_or((0.0, 0.0, 0.0, 0.0));
    [region.0, region.1, region.2, region.3]
}

impl ReservedShaderUniforms {
    // The uniforms of a shader that draws a whole target from an input of
    // `input_size`.
    pub(super) fn of_layer(layer_pixel_rect: [f32; 4], input_size: (f32, f32)) -> Self {
        Self {
            placement: [0.0; 4],
            layer_pixel_rect,
            source_region: None,
            substrate_regions: [None; MAX_SUBSTRATES],
            mask: None,
            logical_size: None,
            alpha: 1.0,
            input_size,
        }
    }

    // Writes the uniforms of `shader` with the reserved slots filled into `out`.
    pub(super) fn write_padded(
        &self,
        shader: &RuntimeShader,
        out: &mut [f32; RuntimeShader::MAX_UNIFORMS],
    ) {
        let stored = shader.uniforms();
        out[..stored.len()].copy_from_slice(stored);
        out[stored.len()..].fill(0.0);
        let (mask_rect, mask_radii) = self
            .mask
            .map_or(([0.0; 4], [0.0; 4]), |mask| (mask.rect, mask.radii));
        let region = self
            .source_region
            .map(|(_, _, width, height)| (width, height));
        let logical = self.logical_size.or(region).unwrap_or(self.input_size);
        for (slot, region) in RuntimeShader::SUBSTRATE_REGION_UNIFORMS
            .iter()
            .zip(self.substrate_regions)
        {
            out[*slot..*slot + 4].copy_from_slice(&region_slot(region));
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
            out[start..start + 4].copy_from_slice(&values);
        }
    }
}
