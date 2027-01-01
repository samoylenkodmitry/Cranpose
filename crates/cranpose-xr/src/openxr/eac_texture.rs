//! Uploads 11-bit Khronos `EAC-NV12` planes into a triple-buffered GLES 3.0 texture ring and draws
//! them into the projection swapchain images of a streamed scene.
//!
//! Uses core OpenGL ES 3.0 `GL_COMPRESSED_R11_EAC` (`y_plane`) and `GL_COMPRESSED_RG11_EAC`
//! (`uv_plane`), avoiding MediaCodec entirely. Rotating across three texture pairs with per-slot
//! dirty-band tracking lets `glCompressedTexSubImage2D` update a slot that the tile GPU is no
//! longer reading, and neutral chroma centers at `1024 / 2047` so smooth flat gray blocks decode
//! with zero hue shift.
#![expect(
    unsafe_code,
    reason = "core GLES 3.0 compressed texture upload and shader draw calls"
)]

use std::num::NonZeroU32;

use glow::HasContext;

use super::external_texture::{
    ExternalTexture, FRAGMENT_FOVEATED, FRAGMENT_FOVEATED_FN, FRAGMENT_FOVEATED_SGSR,
    FRAGMENT_LINEAR_FN, FRAGMENT_PLAIN, FRAGMENT_SGSR, Pass, Shader, begin_fullscreen_state,
    bind_pass_uniforms, create_linear_texture, needed_variants,
};
use crate::CompressedFrame;

// Core OpenGL ES 3.0 Khronos 11-bit unsigned EAC formats.
const GL_COMPRESSED_R11_EAC: u32 = 0x9270;
const GL_COMPRESSED_RG11_EAC: u32 = 0x9272;
// Three texture pairs keep uploads off slots still queued on mobile tile GPUs (2 frames in flight).
const TEXTURE_SLOTS: usize = 3;

// Neutral chroma offset in 11-bit EAC space (`128 * 8 + 4 - 4 = 1024`, exact under table 6/14).
const FRAGMENT_HEAD: &str = r"#version 300 es
precision highp float;
uniform sampler2D y_plane;
uniform sampler2D uv_plane;
uniform float full_range;
uniform vec2 y_scale;
uniform vec2 uv_scale;
uniform vec4 eye_clamp;
in vec2 uv;
out vec4 color;
vec3 ycbcr_to_rgb(float y, vec2 cbcr) {
    if (full_range < 0.5) {
        y = (y - (16.0 / 255.0)) * (255.0 / 219.0);
        cbcr *= (255.0 / 224.0);
    }
    float r = y + 1.5748 * cbcr.y;
    float b = y + 1.8556 * cbcr.x;
    float g = y - 0.187324 * cbcr.x - 0.468124 * cbcr.y;
    return clamp(vec3(r, g, b), 0.0, 1.0);
}
vec3 sample_rgb(vec2 pos) {
    vec2 p = clamp(pos, eye_clamp.xy, eye_clamp.zw);
    float y = texture(y_plane, p * y_scale).r;
    vec2 cbcr = texture(uv_plane, p * uv_scale).rg - vec2(1024.0 / 2047.0);
    return ycbcr_to_rgb(y, cbcr);
}
";

// Luma-only 5-tap contrast-adaptive sharpening for 4:2:0 EAC-NV12: samples `y_plane` at five
// clamped taps, samples `uv_plane` once at the center, and converts YCbCr to RGB once.
const FRAGMENT_EAC_SGSR_COMMON: &str = r"
uniform vec4 clamp_bounds;
uniform vec2 inv_tex_size;
uniform float sharpness;
vec3 sgsr_sample(vec2 pos, float amount) {
    vec2 lo = clamp_bounds.xy * y_scale;
    vec2 hi = clamp_bounds.zw * y_scale;
    vec2 p = pos * y_scale;
    vec2 dx = vec2(inv_tex_size.x * y_scale.x, 0.0);
    vec2 dy = vec2(0.0, inv_tex_size.y * y_scale.y);
    float e = texture(y_plane, clamp(p, lo, hi)).r;
    float b = texture(y_plane, clamp(p - dy, lo, hi)).r;
    float d = texture(y_plane, clamp(p - dx, lo, hi)).r;
    float f = texture(y_plane, clamp(p + dx, lo, hi)).r;
    float h = texture(y_plane, clamp(p + dy, lo, hi)).r;
    float mn = min(e, min(min(b, d), min(f, h)));
    float mx = max(e, max(max(b, d), max(f, h)));
    float contrast = mx - mn;
    if (full_range < 0.5) {
        contrast *= 255.0 / 219.0;
    }
    const float NOISE_FLOOR = 4.0 / 255.0;
    float gate = smoothstep(NOISE_FLOOR, NOISE_FLOOR * 3.0, contrast);
    float adapt = 1.0 - 0.35 * contrast;
    float avg = 0.25 * (b + d + f + h);
    float gain = 0.65 * clamp(amount, 0.0, 2.0) * gate * adapt;
    float y = clamp(e + (e - avg) * gain, mn, mx);
    vec2 uv_p = clamp(pos, eye_clamp.xy, eye_clamp.zw) * uv_scale;
    vec2 cbcr = texture(uv_plane, uv_p).rg - vec2(1024.0 / 2047.0);
    return ycbcr_to_rgb(y, cbcr);
}
";

struct EacShader {
    base: Shader,
    full_range: Option<glow::UniformLocation>,
    y_scale: Option<glow::UniformLocation>,
    uv_scale: Option<glow::UniformLocation>,
    eye_clamp: Option<glow::UniformLocation>,
}

impl EacShader {
    unsafe fn new(gl: &glow::Context, parts: &[&str]) -> Result<Self, String> {
        let mut all = Vec::with_capacity(parts.len() + 1);
        all.push(FRAGMENT_LINEAR_FN);
        all.extend_from_slice(parts);
        // SAFETY: the caller has the GL context current.
        unsafe {
            let base = Shader::with_head(gl, FRAGMENT_HEAD, &all)?;
            gl.use_program(Some(base.program));
            let loc = |name: &str| gl.get_uniform_location(base.program, name);
            gl.uniform_1_i32(loc("y_plane").as_ref(), 0);
            gl.uniform_1_i32(loc("uv_plane").as_ref(), 1);
            gl.use_program(None);
            Ok(Self {
                full_range: loc("full_range"),
                y_scale: loc("y_scale"),
                uv_scale: loc("uv_scale"),
                eye_clamp: loc("eye_clamp"),
                base,
            })
        }
    }
}

struct TextureSlot {
    y_tex: glow::Texture,
    uv_tex: glow::Texture,
    dirty: u64,
    allocated: bool,
}

impl TextureSlot {
    unsafe fn new(gl: &glow::Context) -> Result<Self, String> {
        // SAFETY: the caller has the GL context current.
        unsafe {
            let y_tex = create_linear_texture(gl, glow::TEXTURE_2D)?;
            let uv_tex = match create_linear_texture(gl, glow::TEXTURE_2D) {
                Ok(tex) => tex,
                Err(err) => {
                    gl.delete_texture(y_tex);
                    return Err(err);
                }
            };
            Ok(Self {
                y_tex,
                uv_tex,
                dirty: u64::MAX,
                allocated: false,
            })
        }
    }

    unsafe fn upload_full(&mut self, gl: &glow::Context, frame: &CompressedFrame) {
        let (width, height) = frame.size();
        let (y_tex_w, y_tex_h) = CompressedFrame::y_tex_size(width, height);
        let (uv_tex_w, uv_tex_h) = CompressedFrame::uv_tex_size(width, height);
        let y_bytes = frame.y_blocks();
        let uv_bytes = frame.uv_blocks();
        // SAFETY: slices have exact `y_byte_len` / `uv_byte_len` enforced by `CompressedFrame`.
        unsafe {
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, Some(self.y_tex));
            gl.compressed_tex_image_2d(
                glow::TEXTURE_2D,
                0,
                GL_COMPRESSED_R11_EAC as i32,
                y_tex_w as i32,
                y_tex_h as i32,
                0,
                y_bytes.len() as i32,
                y_bytes,
            );
            gl.active_texture(glow::TEXTURE1);
            gl.bind_texture(glow::TEXTURE_2D, Some(self.uv_tex));
            gl.compressed_tex_image_2d(
                glow::TEXTURE_2D,
                0,
                GL_COMPRESSED_RG11_EAC as i32,
                uv_tex_w as i32,
                uv_tex_h as i32,
                0,
                uv_bytes.len() as i32,
                uv_bytes,
            );
        }
        self.allocated = true;
        self.dirty = 0;
    }

    unsafe fn upload_dirty(&mut self, gl: &glow::Context, frame: &CompressedFrame, mut mask: u64) {
        let (width, height) = frame.size();
        let (y_tex_w, y_tex_h) = CompressedFrame::y_tex_size(width, height);
        let (uv_tex_w, uv_tex_h) = CompressedFrame::uv_tex_size(width, height);
        let y_bytes = frame.y_blocks();
        let uv_bytes = frame.uv_blocks();
        let band_rows = CompressedFrame::band_rows(height);
        let y_stride = CompressedFrame::y_block_row_bytes(width);
        let uv_stride = CompressedFrame::uv_block_row_bytes(width);
        // SAFETY: slices have exact `y_byte_len` / `uv_byte_len` enforced by `CompressedFrame`.
        unsafe {
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, Some(self.y_tex));
            gl.active_texture(glow::TEXTURE1);
            gl.bind_texture(glow::TEXTURE_2D, Some(self.uv_tex));
            while mask != 0 {
                let start_band = mask.trailing_zeros();
                let run_len = (mask >> start_band).trailing_ones();
                let run_bits = if run_len >= 64 {
                    u64::MAX
                } else {
                    ((1_u64 << run_len) - 1) << start_band
                };
                mask &= !run_bits;

                let y_off = start_band * band_rows;
                let y_end = ((start_band + run_len) * band_rows).min(y_tex_h);
                if y_end > y_off {
                    let y_h = y_end - y_off;
                    let byte_off = (y_off as usize / 4) * y_stride;
                    let byte_len = (y_h as usize / 4) * y_stride;
                    gl.active_texture(glow::TEXTURE0);
                    gl.compressed_tex_sub_image_2d(
                        glow::TEXTURE_2D,
                        0,
                        0,
                        y_off as i32,
                        y_tex_w as i32,
                        y_h as i32,
                        GL_COMPRESSED_R11_EAC,
                        glow::CompressedPixelUnpackData::Slice(
                            &y_bytes[byte_off..byte_off + byte_len],
                        ),
                    );
                }

                let uv_off = (start_band * band_rows) / 2;
                let uv_end = (((start_band + run_len) * band_rows) / 2).min(uv_tex_h);
                if uv_end > uv_off {
                    let uv_h = uv_end - uv_off;
                    let byte_off = (uv_off as usize / 4) * uv_stride;
                    let byte_len = (uv_h as usize / 4) * uv_stride;
                    gl.active_texture(glow::TEXTURE1);
                    gl.compressed_tex_sub_image_2d(
                        glow::TEXTURE_2D,
                        0,
                        0,
                        uv_off as i32,
                        uv_tex_w as i32,
                        uv_h as i32,
                        GL_COMPRESSED_RG11_EAC,
                        glow::CompressedPixelUnpackData::Slice(
                            &uv_bytes[byte_off..byte_off + byte_len],
                        ),
                    );
                }
            }
        }
        self.dirty = 0;
    }

    unsafe fn destroy(self, gl: &glow::Context) {
        // SAFETY: the caller has the GL context current and owns both textures.
        unsafe {
            gl.delete_texture(self.y_tex);
            gl.delete_texture(self.uv_tex);
        }
    }
}

unsafe fn create_slots(gl: &glow::Context) -> Result<[TextureSlot; TEXTURE_SLOTS], String> {
    let mut created = Vec::with_capacity(TEXTURE_SLOTS);
    for _ in 0..TEXTURE_SLOTS {
        // SAFETY: the caller has the GL context current.
        match unsafe { TextureSlot::new(gl) } {
            Ok(slot) => created.push(slot),
            Err(err) => {
                for slot in created {
                    // SAFETY: each slot was created on `gl` above and is discarded on error.
                    unsafe { slot.destroy(gl) };
                }
                return Err(err);
            }
        }
    }
    created
        .try_into()
        .map_err(|_| String::from("texture ring size mismatch"))
}

pub(crate) struct EacTexture {
    slots: [TextureSlot; TEXTURE_SLOTS],
    active: usize,
    allocated_size: Option<(u32, u32)>,
    full_range: f32,
    plain: EacShader,
    foveated: Option<EacShader>,
    sgsr: Option<EacShader>,
    foveated_sgsr: Option<EacShader>,
}

impl EacTexture {
    pub(crate) fn new(importer: &ExternalTexture) -> Result<Self, String> {
        let gl = importer.gl();
        // SAFETY: the session's GLES 3.0 context is current on this thread.
        unsafe {
            let plain = EacShader::new(gl, &[FRAGMENT_PLAIN])?;
            let slots = match create_slots(gl) {
                Ok(slots) => slots,
                Err(err) => {
                    gl.delete_program(plain.base.program);
                    return Err(err);
                }
            };
            Ok(Self {
                slots,
                active: 0,
                allocated_size: None,
                full_range: 0.0,
                plain,
                foveated: None,
                sgsr: None,
                foveated_sgsr: None,
            })
        }
    }

    pub(crate) fn draw(
        &mut self,
        importer: &ExternalTexture,
        frame: &CompressedFrame,
        dirty_mask: u64,
        passes: &[Pass<'_>],
    ) -> Result<(), String> {
        let gl = importer.gl();
        self.ensure_shaders(gl, passes)?;
        let (width, height) = frame.size();
        if width == 0 || height == 0 {
            return Err("compressed frame has zero extent".into());
        }
        self.full_range = if frame.full_range() { 1.0 } else { 0.0 };
        // SAFETY: the context is current, and `unit` is restored after `draw_slot`.
        let (unit, slot_idx) = unsafe {
            let unit = gl.get_parameter_i32(glow::ACTIVE_TEXTURE);
            let slot_idx = self.upload(gl, frame, dirty_mask);
            (unit, slot_idx)
        };
        self.draw_slot(importer, slot_idx, (width, height), passes);
        // SAFETY: the context is current and `unit` was queried above.
        unsafe {
            gl.active_texture(unit as u32);
        }
        Ok(())
    }

    // Redraws the currently uploaded active slot without re-uploading compressed blocks.
    pub(crate) fn redraw(
        &mut self,
        importer: &ExternalTexture,
        passes: &[Pass<'_>],
    ) -> Result<(), String> {
        let Some(size) = self.allocated_size else {
            return Ok(());
        };
        if !self.slots[self.active].allocated {
            return Ok(());
        }
        self.ensure_shaders(importer.gl(), passes)?;
        self.draw_slot(importer, self.active, size, passes);
        Ok(())
    }

    fn draw_slot(
        &self,
        importer: &ExternalTexture,
        slot_idx: usize,
        size: (u32, u32),
        passes: &[Pass<'_>],
    ) {
        let gl = importer.gl();
        let (width, height) = size;
        let (y_tex_w, y_tex_h) = CompressedFrame::y_tex_size(width, height);
        let (uv_tex_w, uv_tex_h) = CompressedFrame::uv_tex_size(width, height);
        let (buffer_w, buffer_h) = (width as f32, height as f32);
        let y_scale = (buffer_w / y_tex_w as f32, buffer_h / y_tex_h as f32);
        let uv_scale = (
            (buffer_w * 0.5) / uv_tex_w as f32,
            (buffer_h * 0.5) / uv_tex_h as f32,
        );
        let slot = &self.slots[slot_idx];

        // SAFETY: the context is current and every object belongs to it.
        unsafe {
            let array = gl.get_parameter_i32(glow::VERTEX_ARRAY_BINDING);
            let unit = gl.get_parameter_i32(glow::ACTIVE_TEXTURE);
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, Some(slot.y_tex));
            gl.bind_sampler(0, None);
            gl.active_texture(glow::TEXTURE1);
            gl.bind_texture(glow::TEXTURE_2D, Some(slot.uv_tex));
            gl.bind_sampler(1, None);
            begin_fullscreen_state(gl, importer.array());

            for pass in passes {
                let [left, top, part_w, part_h] = pass.part.map(|px| px as f32);
                let part = [
                    left / buffer_w,
                    top / buffer_h,
                    part_w / buffer_w,
                    part_h / buffer_h,
                ];
                // Keep 4:2:0 bilinear chroma taps strictly inside each eye rectangle.
                let pad_x = 1.0 / buffer_w;
                let pad_y = 1.0 / buffer_h;
                let eye_clamp = [
                    part[0] + pad_x,
                    part[1] + pad_y,
                    part[0] + part[2] - pad_x,
                    part[1] + part[3] - pad_y,
                ];
                gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(pass.target.framebuffer()));
                gl.viewport(0, 0, pass.size.0 as i32, pass.size.1 as i32);
                let shader = match (pass.unwarp, pass.sharpness) {
                    (Some(_), Some(_)) => self.foveated_sgsr.as_ref(),
                    (Some(_), None) => self.foveated.as_ref(),
                    (None, Some(_)) => self.sgsr.as_ref(),
                    (None, None) => Some(&self.plain),
                };
                if let Some(shader) = shader {
                    bind_pass_uniforms(gl, &shader.base, &part, buffer_w, buffer_h, pass);
                    gl.uniform_1_f32(shader.full_range.as_ref(), self.full_range);
                    gl.uniform_2_f32(shader.y_scale.as_ref(), y_scale.0, y_scale.1);
                    gl.uniform_2_f32(shader.uv_scale.as_ref(), uv_scale.0, uv_scale.1);
                    gl.uniform_4_f32_slice(shader.eye_clamp.as_ref(), &eye_clamp);
                    gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
                }
            }

            gl.bind_vertex_array(NonZeroU32::new(array as u32).map(glow::NativeVertexArray));
            gl.use_program(None);
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, None);
            gl.active_texture(glow::TEXTURE1);
            gl.bind_texture(glow::TEXTURE_2D, None);
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, None);
            gl.active_texture(unit as u32);
        }
    }

    pub(crate) fn destroy(self, importer: &ExternalTexture) {
        let gl = importer.gl();
        // SAFETY: the context is current and every object is owned by `self`.
        unsafe {
            for slot in self.slots {
                slot.destroy(gl);
            }
            gl.delete_program(self.plain.base.program);
            for shader in [&self.foveated, &self.sgsr, &self.foveated_sgsr]
                .into_iter()
                .flatten()
            {
                gl.delete_program(shader.base.program);
            }
        }
    }

    unsafe fn upload(
        &mut self,
        gl: &glow::Context,
        frame: &CompressedFrame,
        dirty_mask: u64,
    ) -> usize {
        let (width, height) = frame.size();
        let all_bands = CompressedFrame::all_bands(height);
        let incoming = dirty_mask & all_bands;

        // SAFETY: slices have exact `y_byte_len` / `uv_byte_len` enforced by `CompressedFrame`.
        unsafe {
            if self.allocated_size != Some((width, height)) {
                for slot in &mut self.slots {
                    slot.allocated = false;
                    slot.dirty = all_bands;
                }
                self.allocated_size = Some((width, height));
                self.active = 0;
                self.slots[0].upload_full(gl, frame);
                return 0;
            }

            if incoming == 0
                && self.slots[self.active].allocated
                && self.slots[self.active].dirty == 0
            {
                return self.active;
            }

            for slot in &mut self.slots {
                slot.dirty |= incoming;
            }
            self.active = (self.active + 1) % TEXTURE_SLOTS;
            let slot = &mut self.slots[self.active];
            if !slot.allocated {
                slot.upload_full(gl, frame);
                return self.active;
            }

            let mask = slot.dirty & all_bands;
            slot.upload_dirty(gl, frame, mask);
            self.active
        }
    }

    fn ensure_shaders(&mut self, gl: &glow::Context, passes: &[Pass<'_>]) -> Result<(), String> {
        let (need_foveated, need_sgsr, need_foveated_sgsr) = needed_variants(passes);
        // SAFETY: the GL context is current on this thread.
        unsafe {
            if need_foveated && self.foveated.is_none() {
                self.foveated = Some(EacShader::new(
                    gl,
                    &[FRAGMENT_FOVEATED_FN, FRAGMENT_FOVEATED],
                )?);
            }
            if need_sgsr && self.sgsr.is_none() {
                self.sgsr = Some(EacShader::new(
                    gl,
                    &[FRAGMENT_EAC_SGSR_COMMON, FRAGMENT_SGSR],
                )?);
            }
            if need_foveated_sgsr && self.foveated_sgsr.is_none() {
                self.foveated_sgsr = Some(EacShader::new(
                    gl,
                    &[
                        FRAGMENT_FOVEATED_FN,
                        FRAGMENT_EAC_SGSR_COMMON,
                        FRAGMENT_FOVEATED_SGSR,
                    ],
                )?);
            }
        }
        Ok(())
    }
}
