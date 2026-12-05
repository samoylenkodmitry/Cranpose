//! Quarter-resolution GLES 3 motion-vector and depth pass for `XR_FB_space_warp`.
//!
//! Combines exact rotational camera reprojection with a damped 3x3 Lucas-Kanade optical-flow
//! residual between the previous and current decoded `AHardwareBuffer`s, writing OpenGL ES NDC
//! motion vectors into a `GL_RGBA16F` swapchain and depth into a `GL_DEPTH_COMPONENT24` swapchain.
//! Programs and textures compile lazily on the first SpaceWarp frame so inactive sessions pay zero.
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

const FRAGMENT_SW_HEAD: &str = r"#version 300 es
#extension GL_OES_EGL_image_external_essl3 : require
precision highp float;
uniform samplerExternalOES curr_pic;
uniform samplerExternalOES prev_pic;
uniform mat3 reproj;
uniform vec2 flow_step;
uniform float depth_gl;
uniform float depth_z_scale;
in vec2 ndc;
out vec4 motion_out;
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

const FRAGMENT_SW_MAIN: &str = r"
void main() {
    vec3 h = reproj * vec3(ndc, 1.0);
    float prev_w = max(h.z, 1e-4);
    vec2 prev_ndc = h.xy / prev_w;
    float dz_ndc = clamp(depth_z_scale * (1.0 / prev_w - 1.0), -0.5, 0.5);
    vec2 curr_view = vec2(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
    vec2 prev_view = vec2(prev_ndc.x * 0.5 + 0.5, 0.5 - prev_ndc.y * 0.5);
    vec2 delta_view = vec2(0.0);
    if (prev_view.x > 0.02 && prev_view.x < 0.98 && prev_view.y > 0.02 && prev_view.y < 0.98) {
        float c0 = sw_luma(texture(curr_pic, map_uv(curr_view)).rgb);
        float p_base = sw_luma(texture(prev_pic, map_uv(prev_view)).rgb);
        for (int iter = 0; iter < 2; ++iter) {
            vec2 step_uv = (iter == 0) ? (4.0 * flow_step) : flow_step;
            vec2 pv = clamp(prev_view - delta_view, vec2(0.01), vec2(0.99));
            vec2 dx = vec2(step_uv.x, 0.0);
            vec2 dy = vec2(0.0, step_uv.y);
            float cl = sw_luma(texture(curr_pic, map_uv(curr_view - dx)).rgb);
            float cr = sw_luma(texture(curr_pic, map_uv(curr_view + dx)).rgb);
            float cu = sw_luma(texture(curr_pic, map_uv(curr_view - dy)).rgb);
            float cd = sw_luma(texture(curr_pic, map_uv(curr_view + dy)).rgb);

            float p00 = sw_luma(texture(prev_pic, map_uv(pv)).rgb);
            float pl0 = sw_luma(texture(prev_pic, map_uv(pv - dx)).rgb);
            float pr0 = sw_luma(texture(prev_pic, map_uv(pv + dx)).rgb);
            float p0u = sw_luma(texture(prev_pic, map_uv(pv - dy)).rgb);
            float p0d = sw_luma(texture(prev_pic, map_uv(pv + dy)).rgb);
            float plu = sw_luma(texture(prev_pic, map_uv(pv - dx - dy)).rgb);
            float pru = sw_luma(texture(prev_pic, map_uv(pv + dx - dy)).rgb);
            float pld = sw_luma(texture(prev_pic, map_uv(pv - dx + dy)).rgb);
            float prd = sw_luma(texture(prev_pic, map_uv(pv + dx + dy)).rgb);
            float pl2 = sw_luma(texture(prev_pic, map_uv(pv - 2.0 * dx)).rgb);
            float pr2 = sw_luma(texture(prev_pic, map_uv(pv + 2.0 * dx)).rgb);
            float pu2 = sw_luma(texture(prev_pic, map_uv(pv - 2.0 * dy)).rgb);
            float pd2 = sw_luma(texture(prev_pic, map_uv(pv + 2.0 * dy)).rgb);

            float ix0 = 0.5 * (pr0 - pl0), iy0 = 0.5 * (p0d - p0u), b0 = p00 - c0;
            float ixl = 0.5 * (p00 - pl2), iyl = 0.5 * (pld - plu), bl = pl0 - cl;
            float ixr = 0.5 * (pr2 - p00), iyr = 0.5 * (prd - pru), br = pr0 - cr;
            float ixu = 0.5 * (pru - plu), iyu = 0.5 * (p00 - pu2), bu = p0u - cu;
            float ixd = 0.5 * (prd - pld), iyd = 0.5 * (pd2 - p00), bd = p0d - cd;

            float sxx = 0.004 + ix0 * ix0 + ixl * ixl + ixr * ixr + ixu * ixu + ixd * ixd;
            float syy = 0.004 + iy0 * iy0 + iyl * iyl + iyr * iyr + iyu * iyu + iyd * iyd;
            float sxy = ix0 * iy0 + ixl * iyl + ixr * iyr + ixu * iyu + ixd * iyd;
            float sxt = ix0 * b0 + ixl * bl + ixr * br + ixu * bu + ixd * bd;
            float syt = iy0 * b0 + iyl * bl + iyr * br + iyu * bu + iyd * bd;

            float det = sxx * syy - sxy * sxy;
            if (det > 1e-5) {
                vec2 step_px = vec2(syy * sxt - sxy * syt, sxx * syt - sxy * sxt) / det;
                vec2 inc = clamp(step_px, vec2(-2.0), vec2(2.0)) * step_uv;
                delta_view = clamp(delta_view + inc, vec2(-0.15), vec2(0.15));
            }
        }
        float p_warped = sw_luma(texture(prev_pic, map_uv(clamp(prev_view - delta_view, vec2(0.01), vec2(0.99)))).rgb);
        float err_base = abs(p_base - c0);
        float err_warped = abs(p_warped - c0);
        if (err_warped > err_base + 0.005) {
            delta_view = vec2(0.0);
        }
    }
    vec2 delta_ndc = vec2(2.0 * delta_view.x, -2.0 * delta_view.y);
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

struct MotionShader {
    program: glow::Program,
    curr_pic: Option<glow::UniformLocation>,
    prev_pic: Option<glow::UniformLocation>,
    reproj: Option<glow::UniformLocation>,
    flow_step: Option<glow::UniformLocation>,
    depth_gl: Option<glow::UniformLocation>,
    depth_z_scale: Option<glow::UniformLocation>,
    part: Option<glow::UniformLocation>,
    unwarp: Option<glow::UniformLocation>,
    mirror: Option<glow::UniformLocation>,
}

#[derive(Default)]
pub(super) struct SpaceWarpPass {
    plain: Option<MotionShader>,
    foveated: Option<MotionShader>,
    textures: Option<[glow::Texture; 2]>,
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

    // Runs the motion-vector pass between `curr_buf` and `prev_buf` for every eye in `passes`.
    pub(super) fn draw(
        &mut self,
        importer: &ExternalTexture,
        curr_buf: *mut c_void,
        curr_size: (u32, u32),
        prev_buf: *mut c_void,
        passes: &[MotionPass<'_>],
    ) -> Result<(), String> {
        let gl = importer.gl();
        self.ensure_resources(gl, passes)?;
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
        let (buf_w, buf_h) = (curr_size.0 as f32, curr_size.1 as f32);
        // SAFETY: the GLES context is current and all objects belong to it.
        unsafe {
            let array = gl.get_parameter_i32(glow::VERTEX_ARRAY_BINDING);
            let unit = gl.get_parameter_i32(glow::ACTIVE_TEXTURE);
            importer.bind_external_image(0, curr_tex, curr_img);
            importer.bind_external_image(1, prev_tex, prev_img);
            for state in [
                glow::BLEND,
                glow::SCISSOR_TEST,
                glow::STENCIL_TEST,
                glow::CULL_FACE,
            ] {
                gl.disable(state);
            }
            gl.enable(glow::DEPTH_TEST);
            gl.depth_func(glow::ALWAYS);
            gl.depth_mask(true);
            gl.color_mask(true, true, true, true);
            gl.bind_vertex_array(Some(importer.array()));
            for pass in passes {
                let [left, top, width, height] = pass.part.map(|p| p as f32);
                let part = [left / buf_w, top / buf_h, width / buf_w, height / buf_h];
                let shader = match pass.unwarp {
                    Some(_) => self.foveated.as_ref(),
                    None => self.plain.as_ref(),
                };
                if let Some(shader) = shader {
                    gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(pass.target.0));
                    gl.viewport(0, 0, pass.size.0 as i32, pass.size.1 as i32);
                    gl.use_program(Some(shader.program));
                    gl.uniform_1_i32(shader.curr_pic.as_ref(), 0);
                    gl.uniform_1_i32(shader.prev_pic.as_ref(), 1);
                    gl.uniform_matrix_3_f32_slice(shader.reproj.as_ref(), false, &pass.reproj);
                    gl.uniform_2_f32(
                        shader.flow_step.as_ref(),
                        2.0 / pass.size.0.max(1) as f32,
                        2.0 / pass.size.1.max(1) as f32,
                    );
                    gl.uniform_1_f32(shader.depth_gl.as_ref(), pass.depth_gl);
                    gl.uniform_1_f32(shader.depth_z_scale.as_ref(), pass.depth_z_scale);
                    gl.uniform_4_f32_slice(shader.part.as_ref(), &part);
                    if let Some(unwarp) = pass.unwarp {
                        gl.uniform_4_f32_slice(shader.unwarp.as_ref(), &unwarp.axes());
                        gl.uniform_1_f32(shader.mirror.as_ref(), unwarp.mirror());
                    }
                    gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
                }
            }
            gl.disable(glow::DEPTH_TEST);
            gl.depth_func(glow::LESS);
            gl.bind_vertex_array(NonZeroU32::new(array as u32).map(glow::NativeVertexArray));
            gl.use_program(None);
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, None);
            gl.active_texture(glow::TEXTURE1);
            gl.bind_texture(TEXTURE_EXTERNAL_OES, None);
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(TEXTURE_EXTERNAL_OES, None);
            gl.active_texture(unit as u32);
            importer.destroy_image(prev_img);
            importer.destroy_image(curr_img);
        }
        Ok(())
    }

    pub(super) fn destroy(&mut self, importer: &ExternalTexture) {
        let gl = importer.gl();
        // SAFETY: the GLES context is current and every handle belongs to it.
        unsafe {
            if let Some([t0, t1]) = self.textures.take() {
                gl.delete_texture(t0);
                gl.delete_texture(t1);
            }
            for shader in [self.plain.take(), self.foveated.take()]
                .into_iter()
                .flatten()
            {
                gl.delete_program(shader.program);
            }
        }
    }

    fn ensure_resources(
        &mut self,
        gl: &glow::Context,
        passes: &[MotionPass<'_>],
    ) -> Result<(), String> {
        if self.textures.is_none() {
            // SAFETY: the GLES context is current.
            let pair = unsafe { [create_external_texture(gl)?, create_external_texture(gl)?] };
            self.textures = Some(pair);
        }
        let need_plain = passes.iter().any(|p| p.unwarp.is_none());
        let need_foveated = passes.iter().any(|p| p.unwarp.is_some());
        if need_plain && self.plain.is_none() {
            let frag = format!("{FRAGMENT_SW_HEAD}{FRAGMENT_SW_PLAIN_UV}{FRAGMENT_SW_MAIN}");
            // SAFETY: the GLES context is current.
            self.plain = Some(unsafe { MotionShader::new(gl, &frag)? });
        }
        if need_foveated && self.foveated.is_none() {
            let frag = format!(
                "{FRAGMENT_SW_HEAD}{FRAGMENT_FOVEATED_FN}{FRAGMENT_SW_FOVEATED_UV}{FRAGMENT_SW_MAIN}"
            );
            // SAFETY: the GLES context is current.
            self.foveated = Some(unsafe { MotionShader::new(gl, &frag)? });
        }
        Ok(())
    }
}

impl MotionShader {
    unsafe fn new(gl: &glow::Context, fragment: &str) -> Result<Self, String> {
        // SAFETY: the caller has the context current.
        unsafe {
            let program = link_program(gl, VERTEX_SW, fragment)?;
            let loc = |name: &str| gl.get_uniform_location(program, name);
            Ok(Self {
                program,
                curr_pic: loc("curr_pic"),
                prev_pic: loc("prev_pic"),
                reproj: loc("reproj"),
                flow_step: loc("flow_step"),
                depth_gl: loc("depth_gl"),
                depth_z_scale: loc("depth_z_scale"),
                part: loc("part"),
                unwarp: loc("unwarp"),
                mirror: loc("mirror"),
            })
        }
    }
}
