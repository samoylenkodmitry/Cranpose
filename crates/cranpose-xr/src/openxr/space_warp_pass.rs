//! Quarter-resolution GLES 3 motion-vector and depth pass for `XR_FB_space_warp`.
//!
//! Combines exact 6-DOF camera reprojection with a pre-filtered 4-level mipmap-pyramid Lucas-Kanade
//! optical-flow residual between the previous and current decoded `AHardwareBuffer`s, gated by a
//! 3x3 patch SAD and contrast check before smoothing into `GL_RGBA16F` and `GL_DEPTH_COMPONENT24`.
//! Programs and scratch targets compile lazily on the first SpaceWarp frame so inactive sessions pay zero.
#![expect(
    unsafe_code,
    reason = "GLES 3 framebuffer, texture, and shader bindings for XR_FB_space_warp"
)]

use std::{ffi::c_void, num::NonZeroU32};

use glow::HasContext;

use super::external_texture::{
    ExternalTexture, FRAGMENT_FOVEATED_FN, TEXTURE_EXTERNAL_OES, create_external_texture,
    link_program,
};
use crate::foveated_unwarp::FoveatedUnwarp;

// `GL_RGBA16F`: recommended motion-vector color format for `XR_FB_space_warp`.
pub(super) const MOTION_VECTOR_FORMAT: u32 = 0x881A;
// Preferred depth formats for `XR_FB_space_warp`.
pub(super) const DEPTH_FORMATS: [u32; 3] = [
    0x81A6, // GL_DEPTH_COMPONENT24
    0x88F0, // GL_DEPTH24_STENCIL8
    0x81A5, // GL_DEPTH_COMPONENT16
];

const VERTEX_SW: &str = r"#version 300 es
out vec2 ndc;
void main() {
    vec2 corner = vec2(float(gl_VertexID & 1), float(gl_VertexID >> 1));
    ndc = corner * 2.0 - 1.0;
    gl_Position = vec4(ndc, 0.0, 1.0);
}
";

const FRAGMENT_DOWNSAMPLE_HEAD: &str = r"#version 300 es
#extension GL_OES_EGL_image_external_essl3 : require
precision highp float;
uniform samplerExternalOES pic;
uniform vec2 inv_flow_size;
in vec2 ndc;
out vec4 luma_out;
float sw_luma(vec3 rgb) {
    return 0.25 * rgb.r + 0.5 * rgb.g + 0.25 * rgb.b;
}
";

const FRAGMENT_SW_PLAIN_UV: &str = r"
uniform vec4 part;
vec2 map_uv(vec2 view_uv) {
    return part.xy + clamp(view_uv, 0.0, 1.0) * part.zw;
}
";

const FRAGMENT_SW_FOVEATED_UV: &str = r"
vec2 map_uv(vec2 view_uv) {
    return foveated_uv(clamp(view_uv, 0.0, 1.0));
}
";

// 4x4 bilinear area average into bottom-up OpenGL texture coordinates so mipmap generation
// removes high-frequency aliasing before optical-flow gradients are taken.
const FRAGMENT_DOWNSAMPLE_MAIN: &str = r"
void main() {
    vec2 view_uv = vec2(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
    float sum = 0.0;
    for (int oy = 0; oy < 4; ++oy) {
        float dy = (float(oy) - 1.5) * 0.25 * inv_flow_size.y;
        for (int ox = 0; ox < 4; ++ox) {
            float dx = (float(ox) - 1.5) * 0.25 * inv_flow_size.x;
            sum += sw_luma(texture(pic, map_uv(view_uv + vec2(dx, dy))).rgb);
        }
    }
    luma_out = vec4(sum * 0.0625, 0.0, 0.0, 1.0);
}
";

// 4-level coarse-to-fine Lucas-Kanade solver over pre-filtered mipmap pyramids (`GL_R8`), gated by
// a 3x3 patch SAD and current-frame contrast check so static areas, text, strobes, and disoccluded
// backgrounds stay zero.
const FRAGMENT_FLOW_SOLVE: &str = r"#version 300 es
precision highp float;
uniform sampler2D curr_luma;
uniform sampler2D prev_luma;
uniform mat3 reproj;
uniform vec2 inv_flow_size;
in vec2 ndc;
out vec4 flow_out;

void main() {
    vec3 h = reproj * vec3(ndc, 1.0);
    float prev_w = max(h.z, 1e-4);
    vec2 prev_ndc = h.xy / prev_w;
    vec2 curr_uv = ndc * 0.5 + 0.5;
    vec2 prev_uv = prev_ndc * 0.5 + 0.5;
    vec2 delta_uv = vec2(0.0);
    if (prev_uv.x > 0.04 && prev_uv.x < 0.96 && prev_uv.y > 0.04 && prev_uv.y < 0.96) {
        for (int iter = 0; iter < 4; ++iter) {
            float lod = float(3 - iter);
            float scale = exp2(lod);
            vec2 step_uv = scale * inv_flow_size;
            vec2 dx = vec2(step_uv.x, 0.0);
            vec2 dy = vec2(0.0, step_uv.y);
            vec2 pv = clamp(prev_uv - delta_uv, vec2(0.02), vec2(0.98));

            float c0 = textureLod(curr_luma, curr_uv, lod).r;
            float cl = textureLod(curr_luma, curr_uv - dx, lod).r;
            float cr = textureLod(curr_luma, curr_uv + dx, lod).r;
            float cd = textureLod(curr_luma, curr_uv - dy, lod).r;
            float cu = textureLod(curr_luma, curr_uv + dy, lod).r;

            float p00 = textureLod(prev_luma, pv, lod).r;
            float pl0 = textureLod(prev_luma, pv - dx, lod).r;
            float pr0 = textureLod(prev_luma, pv + dx, lod).r;
            float p0d = textureLod(prev_luma, pv - dy, lod).r;
            float p0u = textureLod(prev_luma, pv + dy, lod).r;
            float pld = textureLod(prev_luma, pv - dx - dy, lod).r;
            float prd = textureLod(prev_luma, pv + dx - dy, lod).r;
            float plu = textureLod(prev_luma, pv - dx + dy, lod).r;
            float pru = textureLod(prev_luma, pv + dx + dy, lod).r;
            float pl2 = textureLod(prev_luma, pv - 2.0 * dx, lod).r;
            float pr2 = textureLod(prev_luma, pv + 2.0 * dx, lod).r;
            float pd2 = textureLod(prev_luma, pv - 2.0 * dy, lod).r;
            float pu2 = textureLod(prev_luma, pv + 2.0 * dy, lod).r;

            float ix0 = 0.5 * (pr0 - pl0), iy0 = 0.5 * (p0u - p0d), b0 = p00 - c0;
            float ixl = 0.5 * (p00 - pl2), iyl = 0.5 * (plu - pld), bl = pl0 - cl;
            float ixr = 0.5 * (pr2 - p00), iyr = 0.5 * (pru - prd), br = pr0 - cr;
            float ixd = 0.5 * (prd - pld), iyd = 0.5 * (p00 - pd2), bd = p0d - cd;
            float ixu = 0.5 * (pru - plu), iyu = 0.5 * (pu2 - p00), bu = p0u - cu;

            float sxx = 0.010 + ix0 * ix0 + ixl * ixl + ixr * ixr + ixd * ixd + ixu * ixu;
            float syy = 0.010 + iy0 * iy0 + iyl * iyl + iyr * iyr + iyd * iyd + iyu * iyu;
            float sxy = ix0 * iy0 + ixl * iyl + ixr * iyr + ixd * iyd + ixu * iyu;
            float sxt = ix0 * b0 + ixl * bl + ixr * br + ixd * bd + ixu * bu;
            float syt = iy0 * b0 + iyl * bl + iyr * br + iyd * bd + iyu * bu;

            float det = sxx * syy - sxy * sxy;
            if (det > 1e-5) {
                vec2 step_px = vec2(syy * sxt - sxy * syt, sxx * syt - sxy * sxt) / det;
                vec2 inc = clamp(step_px, vec2(-1.5), vec2(1.5)) * step_uv;
                delta_uv = clamp(delta_uv + inc, vec2(-0.08), vec2(0.08));
            }
        }

        // Verify over a 3x3 patch that the warped match reduces photometric error on textured pixels.
        vec2 pv_warped = clamp(prev_uv - delta_uv, vec2(0.02), vec2(0.98));
        float sad_base = 0.0;
        float sad_warped = 0.0;
        float c_min = 1.0;
        float c_max = 0.0;
        for (int oy = -1; oy <= 1; ++oy) {
            for (int ox = -1; ox <= 1; ++ox) {
                vec2 off = vec2(float(ox), float(oy)) * inv_flow_size;
                float c = textureLod(curr_luma, curr_uv + off, 0.0).r;
                c_min = min(c_min, c);
                c_max = max(c_max, c);
                sad_base += abs(textureLod(prev_luma, prev_uv + off, 0.0).r - c);
                sad_warped += abs(textureLod(prev_luma, pv_warped + off, 0.0).r - c);
            }
        }
        float ratio = sad_warped / max(sad_base, 1e-4);
        float conf = smoothstep(0.60, 0.30, ratio)
            * smoothstep(0.12, 0.28, sad_base)
            * smoothstep(0.04, 0.12, c_max - c_min);
        delta_uv *= conf;
    }
    flow_out = vec4(2.0 * delta_uv, 0.0, 0.0);
}
";

// Spatially smooths the residual flow field and combines it with exact full-resolution 6-DOF
// camera reprojection and hyperbolic depth.
const FRAGMENT_COMPOSE_MOTION: &str = r"#version 300 es
precision highp float;
uniform sampler2D flow_tex;
uniform mat3 reproj;
uniform vec2 inv_flow_size;
uniform float depth_gl;
uniform float depth_z_scale;
in vec2 ndc;
out vec4 motion_out;

void main() {
    vec3 h = reproj * vec3(ndc, 1.0);
    float prev_w = max(h.z, 1e-4);
    vec2 prev_ndc = h.xy / prev_w;
    float dz_ndc = clamp(depth_z_scale * (1.0 / prev_w - 1.0), -0.5, 0.5);
    vec2 uv = ndc * 0.5 + 0.5;
    vec2 o = 0.75 * inv_flow_size;
    vec2 delta_ndc = 0.25 * (
        texture(flow_tex, uv + vec2(-o.x, -o.y)).rg +
        texture(flow_tex, uv + vec2( o.x, -o.y)).rg +
        texture(flow_tex, uv + vec2(-o.x,  o.y)).rg +
        texture(flow_tex, uv + vec2( o.x,  o.y)).rg
    );
    motion_out = vec4((ndc - prev_ndc) + delta_ndc, dz_ndc, 0.0);
    gl_FragDepth = depth_gl;
}
";

// Framebuffer pairing a `GL_RGBA16F` motion-vector texture and a depth texture.
pub(super) struct MotionTarget(glow::Framebuffer);

// Parameters for one eye's quarter-resolution SpaceWarp motion-vector pass.
pub(super) struct MotionPass<'a> {
    pub(super) target: &'a MotionTarget,
    pub(super) size: (u32, u32),
    pub(super) part: [u32; 4],
    pub(super) unwarp: Option<&'a FoveatedUnwarp>,
    pub(super) reproj: [f32; 9],
    pub(super) depth_gl: f32,
    pub(super) depth_z_scale: f32,
}

struct DownsampleShader {
    program: glow::Program,
    pic: Option<glow::UniformLocation>,
    inv_flow_size: Option<glow::UniformLocation>,
    part: Option<glow::UniformLocation>,
    unwarp: Option<glow::UniformLocation>,
    mirror: Option<glow::UniformLocation>,
}

struct FlowSolveShader {
    program: glow::Program,
    curr_luma: Option<glow::UniformLocation>,
    prev_luma: Option<glow::UniformLocation>,
    reproj: Option<glow::UniformLocation>,
    inv_flow_size: Option<glow::UniformLocation>,
}

struct ComposeShader {
    program: glow::Program,
    flow_tex: Option<glow::UniformLocation>,
    reproj: Option<glow::UniformLocation>,
    inv_flow_size: Option<glow::UniformLocation>,
    depth_gl: Option<glow::UniformLocation>,
    depth_z_scale: Option<glow::UniformLocation>,
}

struct ScratchTarget {
    texture: glow::Texture,
    fbo: glow::Framebuffer,
}

struct FlowScratch {
    size: (u32, u32),
    curr_luma: ScratchTarget,
    prev_luma: ScratchTarget,
    flow: ScratchTarget,
}

#[derive(Default)]
pub(super) struct SpaceWarpPass {
    downsample_plain: Option<DownsampleShader>,
    downsample_foveated: Option<DownsampleShader>,
    flow_solve: Option<FlowSolveShader>,
    compose: Option<ComposeShader>,
    textures: Option<[glow::Texture; 2]>,
    scratch: Option<FlowScratch>,
}

impl SpaceWarpPass {
    pub(super) fn target(
        importer: &ExternalTexture,
        motion_tex: u32,
        depth_tex: u32,
    ) -> Result<MotionTarget, String> {
        let motion = NonZeroU32::new(motion_tex).ok_or("SpaceWarp motion image with no GL name")?;
        let depth = NonZeroU32::new(depth_tex).ok_or("SpaceWarp depth image with no GL name")?;
        let gl = importer.gl();
        // SAFETY: the GLES context is current and both textures are live OpenXR swapchain images.
        unsafe {
            let fbo = gl.create_framebuffer()?;
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(fbo));
            gl.framebuffer_texture_2d(
                glow::DRAW_FRAMEBUFFER,
                glow::COLOR_ATTACHMENT0,
                glow::TEXTURE_2D,
                Some(glow::NativeTexture(motion)),
                0,
            );
            gl.framebuffer_texture_2d(
                glow::DRAW_FRAMEBUFFER,
                glow::DEPTH_ATTACHMENT,
                glow::TEXTURE_2D,
                Some(glow::NativeTexture(depth)),
                0,
            );
            let complete = gl.check_framebuffer_status(glow::DRAW_FRAMEBUFFER);
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, None);
            if complete != glow::FRAMEBUFFER_COMPLETE {
                gl.delete_framebuffer(fbo);
                return Err(format!("SpaceWarp framebuffer incomplete: {complete:#x}"));
            }
            Ok(MotionTarget(fbo))
        }
    }

    pub(super) fn delete_target(importer: &ExternalTexture, target: MotionTarget) {
        // SAFETY: the context is current and `target` owns its framebuffer.
        unsafe { importer.gl().delete_framebuffer(target.0) };
    }

    // Clears motion vectors to zero and depth to `depth_gl` when no previous frame is available yet.
    pub(super) fn clear(
        importer: &ExternalTexture,
        target: &MotionTarget,
        size: (u32, u32),
        depth_gl: f32,
    ) {
        let gl = importer.gl();
        // SAFETY: the context is current and `target` is complete.
        unsafe {
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(target.0));
            gl.viewport(0, 0, size.0 as i32, size.1 as i32);
            gl.disable(glow::SCISSOR_TEST);
            gl.color_mask(true, true, true, true);
            gl.depth_mask(true);
            gl.clear_color(0.0, 0.0, 0.0, 0.0);
            gl.clear_depth_f32(depth_gl);
            gl.clear(glow::COLOR_BUFFER_BIT | glow::DEPTH_BUFFER_BIT);
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, None);
        }
    }

    // Runs the pre-filtered pyramid optical flow and 6-DOF motion-vector pass for every eye.
    pub(super) fn draw(
        &mut self,
        importer: &ExternalTexture,
        curr_buf: *mut c_void,
        curr_size: (u32, u32),
        prev_buf: *mut c_void,
        passes: &[MotionPass<'_>],
    ) -> Result<(), String> {
        let Some(first) = passes.first() else {
            return Ok(());
        };
        let gl = importer.gl();
        let flow_size = ((first.size.0 / 4).max(16), (first.size.1 / 4).max(16));
        self.ensure_resources(gl, passes, flow_size)?;
        let Some([curr_tex, prev_tex]) = self.textures else {
            return Err("SpaceWarp external textures unavailable".into());
        };
        // SAFETY: both buffers are live AHardwareBuffers held by the caller.
        let curr_img = unsafe { importer.import_image(curr_buf)? };
        let prev_img = match unsafe { importer.import_image(prev_buf) } {
            Ok(img) => img,
            Err(err) => {
                unsafe { importer.destroy_image(curr_img) };
                return Err(err);
            }
        };
        // SAFETY: the GLES context is current and all objects belong to it.
        unsafe {
            let array = gl.get_parameter_i32(glow::VERTEX_ARRAY_BINDING);
            let unit = gl.get_parameter_i32(glow::ACTIVE_TEXTURE);
            importer.bind_external_image(0, curr_tex, curr_img);
            importer.bind_external_image(1, prev_tex, prev_img);
            // Clear any sampler objects left by wgpu on scratch texture units 2 and 3.
            gl.bind_sampler(2, None);
            gl.bind_sampler(3, None);
            for state in [
                glow::BLEND,
                glow::SCISSOR_TEST,
                glow::STENCIL_TEST,
                glow::CULL_FACE,
                glow::DEPTH_TEST,
            ] {
                gl.disable(state);
            }
            gl.color_mask(true, true, true, true);
            gl.depth_mask(false);
            gl.bind_vertex_array(Some(importer.array()));

            let buf_size = (curr_size.0 as f32, curr_size.1 as f32);
            for pass in passes {
                self.draw_eye(gl, pass, buf_size);
            }

            gl.disable(glow::DEPTH_TEST);
            gl.depth_func(glow::LESS);
            gl.depth_mask(true);
            gl.bind_vertex_array(NonZeroU32::new(array as u32).map(glow::NativeVertexArray));
            gl.use_program(None);
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, None);
            for tex_unit in [glow::TEXTURE3, glow::TEXTURE2] {
                gl.active_texture(tex_unit);
                gl.bind_texture(glow::TEXTURE_2D, None);
            }
            for tex_unit in [glow::TEXTURE1, glow::TEXTURE0] {
                gl.active_texture(tex_unit);
                gl.bind_texture(TEXTURE_EXTERNAL_OES, None);
            }
            gl.active_texture(unit as u32);
            importer.destroy_image(prev_img);
            importer.destroy_image(curr_img);
        }
        Ok(())
    }

    unsafe fn draw_eye(&self, gl: &glow::Context, pass: &MotionPass<'_>, buf_size: (f32, f32)) {
        let (Some(scratch), Some(flow_solve), Some(compose)) = (
            self.scratch.as_ref(),
            self.flow_solve.as_ref(),
            self.compose.as_ref(),
        ) else {
            return;
        };
        let ds_shader = match pass.unwarp {
            Some(_) => self.downsample_foveated.as_ref(),
            None => self.downsample_plain.as_ref(),
        };
        let Some(ds_shader) = ds_shader else {
            return;
        };
        let [left, top, width, height] = pass.part.map(|p| p as f32);
        let part = [
            left / buf_size.0,
            top / buf_size.1,
            width / buf_size.0,
            height / buf_size.1,
        ];
        let inv_flow = [1.0 / scratch.size.0 as f32, 1.0 / scratch.size.1 as f32];
        let curr_input = DownsampleInput {
            size: scratch.size,
            pic_unit: 0,
            inv_flow,
            part,
            unwarp: pass.unwarp,
        };
        let prev_input = DownsampleInput {
            pic_unit: 1,
            ..curr_input
        };
        // SAFETY: caller ensures GL context and textures are bound and valid.
        unsafe {
            gl.disable(glow::DEPTH_TEST);
            gl.depth_mask(false);
            downsample_luma(gl, ds_shader, &scratch.curr_luma, &curr_input);
            downsample_luma(gl, ds_shader, &scratch.prev_luma, &prev_input);
            solve_flow(gl, flow_solve, scratch, inv_flow, &pass.reproj);
            compose_motion(gl, compose, scratch.flow.texture, pass, inv_flow);
        }
    }

    pub(super) fn destroy(&mut self, importer: &ExternalTexture) {
        let gl = importer.gl();
        // SAFETY: the GLES context is current and every handle belongs to it.
        unsafe {
            if let Some([t0, t1]) = self.textures.take() {
                gl.delete_texture(t0);
                gl.delete_texture(t1);
            }
            if let Some(scratch) = self.scratch.take() {
                scratch.destroy(gl);
            }
            for prog in [
                self.downsample_plain.take().map(|s| s.program),
                self.downsample_foveated.take().map(|s| s.program),
                self.flow_solve.take().map(|s| s.program),
                self.compose.take().map(|s| s.program),
            ]
            .into_iter()
            .flatten()
            {
                gl.delete_program(prog);
            }
        }
    }

    fn ensure_resources(
        &mut self,
        gl: &glow::Context,
        passes: &[MotionPass<'_>],
        flow_size: (u32, u32),
    ) -> Result<(), String> {
        if self.textures.is_none() {
            // SAFETY: the GLES context is current.
            let pair = unsafe { [create_external_texture(gl)?, create_external_texture(gl)?] };
            self.textures = Some(pair);
        }
        if self.scratch.as_ref().is_none_or(|s| s.size != flow_size) {
            if let Some(old) = self.scratch.take() {
                // SAFETY: the GLES context is current.
                unsafe { old.destroy(gl) };
            }
            // SAFETY: the GLES context is current.
            self.scratch = Some(unsafe { FlowScratch::new(gl, flow_size)? });
        }
        let need_plain = passes.iter().any(|p| p.unwarp.is_none());
        let need_foveated = passes.iter().any(|p| p.unwarp.is_some());
        if need_plain && self.downsample_plain.is_none() {
            let frag = format!(
                "{FRAGMENT_DOWNSAMPLE_HEAD}{FRAGMENT_SW_PLAIN_UV}{FRAGMENT_DOWNSAMPLE_MAIN}"
            );
            // SAFETY: the GLES context is current.
            self.downsample_plain = Some(unsafe { DownsampleShader::new(gl, &frag)? });
        }
        if need_foveated && self.downsample_foveated.is_none() {
            let frag = format!(
                "{FRAGMENT_DOWNSAMPLE_HEAD}{FRAGMENT_FOVEATED_FN}{FRAGMENT_SW_FOVEATED_UV}{FRAGMENT_DOWNSAMPLE_MAIN}"
            );
            // SAFETY: the GLES context is current.
            self.downsample_foveated = Some(unsafe { DownsampleShader::new(gl, &frag)? });
        }
        if self.flow_solve.is_none() {
            // SAFETY: the GLES context is current.
            self.flow_solve = Some(unsafe { FlowSolveShader::new(gl)? });
        }
        if self.compose.is_none() {
            // SAFETY: the GLES context is current.
            self.compose = Some(unsafe { ComposeShader::new(gl)? });
        }
        Ok(())
    }
}

struct DownsampleInput<'a> {
    size: (u32, u32),
    pic_unit: i32,
    inv_flow: [f32; 2],
    part: [f32; 4],
    unwarp: Option<&'a FoveatedUnwarp>,
}

enum ScratchKind {
    LumaPyramid,
    FlowField,
}

unsafe fn downsample_luma(
    gl: &glow::Context,
    shader: &DownsampleShader,
    target: &ScratchTarget,
    input: &DownsampleInput<'_>,
) {
    // SAFETY: caller guarantees valid GL context and resources.
    unsafe {
        gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(target.fbo));
        gl.viewport(0, 0, input.size.0 as i32, input.size.1 as i32);
        gl.use_program(Some(shader.program));
        gl.uniform_1_i32(shader.pic.as_ref(), input.pic_unit);
        gl.uniform_2_f32(
            shader.inv_flow_size.as_ref(),
            input.inv_flow[0],
            input.inv_flow[1],
        );
        gl.uniform_4_f32_slice(shader.part.as_ref(), &input.part);
        if let Some(unwarp) = input.unwarp {
            gl.uniform_4_f32_slice(shader.unwarp.as_ref(), &unwarp.axes());
            gl.uniform_1_f32(shader.mirror.as_ref(), unwarp.mirror());
        }
        gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
        // Unbind the FBO before generating mipmaps so tiled GPUs flush level 0 cleanly.
        gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, None);
        gl.active_texture(glow::TEXTURE2);
        gl.bind_texture(glow::TEXTURE_2D, Some(target.texture));
        gl.generate_mipmap(glow::TEXTURE_2D);
        gl.bind_texture(glow::TEXTURE_2D, None);
    }
}

unsafe fn solve_flow(
    gl: &glow::Context,
    shader: &FlowSolveShader,
    scratch: &FlowScratch,
    inv_flow: [f32; 2],
    reproj: &[f32; 9],
) {
    // SAFETY: caller guarantees valid GL context and resources.
    unsafe {
        gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(scratch.flow.fbo));
        gl.viewport(0, 0, scratch.size.0 as i32, scratch.size.1 as i32);
        gl.use_program(Some(shader.program));
        gl.active_texture(glow::TEXTURE2);
        gl.bind_texture(glow::TEXTURE_2D, Some(scratch.curr_luma.texture));
        gl.active_texture(glow::TEXTURE3);
        gl.bind_texture(glow::TEXTURE_2D, Some(scratch.prev_luma.texture));
        gl.uniform_1_i32(shader.curr_luma.as_ref(), 2);
        gl.uniform_1_i32(shader.prev_luma.as_ref(), 3);
        gl.uniform_matrix_3_f32_slice(shader.reproj.as_ref(), false, reproj);
        gl.uniform_2_f32(shader.inv_flow_size.as_ref(), inv_flow[0], inv_flow[1]);
        gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
        gl.bind_texture(glow::TEXTURE_2D, None);
        gl.active_texture(glow::TEXTURE2);
        gl.bind_texture(glow::TEXTURE_2D, None);
    }
}

unsafe fn compose_motion(
    gl: &glow::Context,
    shader: &ComposeShader,
    flow_tex: glow::Texture,
    pass: &MotionPass<'_>,
    inv_flow: [f32; 2],
) {
    // SAFETY: caller guarantees valid GL context and resources.
    unsafe {
        gl.enable(glow::DEPTH_TEST);
        gl.depth_func(glow::ALWAYS);
        gl.depth_mask(true);
        gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(pass.target.0));
        gl.viewport(0, 0, pass.size.0 as i32, pass.size.1 as i32);
        gl.use_program(Some(shader.program));
        gl.active_texture(glow::TEXTURE2);
        gl.bind_texture(glow::TEXTURE_2D, Some(flow_tex));
        gl.uniform_1_i32(shader.flow_tex.as_ref(), 2);
        gl.uniform_matrix_3_f32_slice(shader.reproj.as_ref(), false, &pass.reproj);
        gl.uniform_2_f32(shader.inv_flow_size.as_ref(), inv_flow[0], inv_flow[1]);
        gl.uniform_1_f32(shader.depth_gl.as_ref(), pass.depth_gl);
        gl.uniform_1_f32(shader.depth_z_scale.as_ref(), pass.depth_z_scale);
        gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
        gl.bind_texture(glow::TEXTURE_2D, None);
    }
}

impl ScratchTarget {
    unsafe fn new(gl: &glow::Context, size: (u32, u32), kind: ScratchKind) -> Result<Self, String> {
        let (internal_format, format, ty, min_filter, mipmapped) = match kind {
            ScratchKind::LumaPyramid => (
                glow::R8 as i32,
                glow::RED,
                glow::UNSIGNED_BYTE,
                glow::LINEAR_MIPMAP_LINEAR,
                true,
            ),
            ScratchKind::FlowField => (
                MOTION_VECTOR_FORMAT as i32,
                glow::RGBA,
                glow::HALF_FLOAT,
                glow::LINEAR,
                false,
            ),
        };
        // SAFETY: caller ensures GLES context is current.
        unsafe {
            let texture = gl.create_texture()?;
            gl.bind_texture(glow::TEXTURE_2D, Some(texture));
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MIN_FILTER,
                min_filter as i32,
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MAG_FILTER,
                glow::LINEAR as i32,
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_WRAP_S,
                glow::CLAMP_TO_EDGE as i32,
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_WRAP_T,
                glow::CLAMP_TO_EDGE as i32,
            );
            gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                internal_format,
                size.0 as i32,
                size.1 as i32,
                0,
                format,
                ty,
                glow::PixelUnpackData::Slice(None),
            );
            if mipmapped {
                gl.generate_mipmap(glow::TEXTURE_2D);
            }
            let fbo = gl.create_framebuffer()?;
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(fbo));
            gl.framebuffer_texture_2d(
                glow::DRAW_FRAMEBUFFER,
                glow::COLOR_ATTACHMENT0,
                glow::TEXTURE_2D,
                Some(texture),
                0,
            );
            let complete = gl.check_framebuffer_status(glow::DRAW_FRAMEBUFFER);
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, None);
            gl.bind_texture(glow::TEXTURE_2D, None);
            if complete != glow::FRAMEBUFFER_COMPLETE {
                gl.delete_framebuffer(fbo);
                gl.delete_texture(texture);
                return Err(format!("SpaceWarp scratch FBO incomplete: {complete:#x}"));
            }
            Ok(Self { texture, fbo })
        }
    }

    unsafe fn destroy(self, gl: &glow::Context) {
        // SAFETY: caller ensures GLES context is current.
        unsafe {
            gl.delete_framebuffer(self.fbo);
            gl.delete_texture(self.texture);
        }
    }
}

impl FlowScratch {
    unsafe fn new(gl: &glow::Context, size: (u32, u32)) -> Result<Self, String> {
        // SAFETY: caller ensures GLES context is current.
        unsafe {
            let curr_luma = ScratchTarget::new(gl, size, ScratchKind::LumaPyramid)?;
            let prev_luma = match ScratchTarget::new(gl, size, ScratchKind::LumaPyramid) {
                Ok(t) => t,
                Err(err) => {
                    curr_luma.destroy(gl);
                    return Err(err);
                }
            };
            let flow = match ScratchTarget::new(gl, size, ScratchKind::FlowField) {
                Ok(t) => t,
                Err(err) => {
                    curr_luma.destroy(gl);
                    prev_luma.destroy(gl);
                    return Err(err);
                }
            };
            Ok(Self {
                size,
                curr_luma,
                prev_luma,
                flow,
            })
        }
    }

    unsafe fn destroy(self, gl: &glow::Context) {
        // SAFETY: caller ensures GLES context is current.
        unsafe {
            self.curr_luma.destroy(gl);
            self.prev_luma.destroy(gl);
            self.flow.destroy(gl);
        }
    }
}

impl DownsampleShader {
    unsafe fn new(gl: &glow::Context, fragment: &str) -> Result<Self, String> {
        // SAFETY: caller ensures GLES context is current.
        unsafe {
            let program = link_program(gl, VERTEX_SW, fragment)?;
            let loc = |name: &str| gl.get_uniform_location(program, name);
            Ok(Self {
                program,
                pic: loc("pic"),
                inv_flow_size: loc("inv_flow_size"),
                part: loc("part"),
                unwarp: loc("unwarp"),
                mirror: loc("mirror"),
            })
        }
    }
}

impl FlowSolveShader {
    unsafe fn new(gl: &glow::Context) -> Result<Self, String> {
        // SAFETY: caller ensures GLES context is current.
        unsafe {
            let program = link_program(gl, VERTEX_SW, FRAGMENT_FLOW_SOLVE)?;
            let loc = |name: &str| gl.get_uniform_location(program, name);
            Ok(Self {
                program,
                curr_luma: loc("curr_luma"),
                prev_luma: loc("prev_luma"),
                reproj: loc("reproj"),
                inv_flow_size: loc("inv_flow_size"),
            })
        }
    }
}

impl ComposeShader {
    unsafe fn new(gl: &glow::Context) -> Result<Self, String> {
        // SAFETY: caller ensures GLES context is current.
        unsafe {
            let program = link_program(gl, VERTEX_SW, FRAGMENT_COMPOSE_MOTION)?;
            let loc = |name: &str| gl.get_uniform_location(program, name);
            Ok(Self {
                program,
                flow_tex: loc("flow_tex"),
                reproj: loc("reproj"),
                inv_flow_size: loc("inv_flow_size"),
                depth_gl: loc("depth_gl"),
                depth_z_scale: loc("depth_z_scale"),
            })
        }
    }
}
