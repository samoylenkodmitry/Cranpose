use cranpose_render_common::graph::{LayerNode, ProjectiveTransform, RenderNode};
use cranpose_shader_precompile::{PrecompileTarget, RuntimeShaderBundle};
use cranpose_ui_graphics::{
    Color, GraphicsLayer, RUNTIME_SHADER_PRELUDE_WGSL, Rect, RenderEffect, RuntimeShader,
};

use crate::{shared_test_support, support};

pub(crate) fn parity_test_dir(tag: &str) -> std::path::PathBuf {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("unix clock")
        .as_nanos();
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../target/test-output")
        .join(format!("cranpose_{tag}_{}_{stamp}", std::process::id()));
    drop(std::fs::remove_dir_all(&dir));
    std::fs::create_dir_all(&dir).expect("create test output dir");
    dir
}

fn parity_scene(shader: RuntimeShader, width: u32, height: u32) -> LayerNode {
    let rect = Rect {
        x: 0.0,
        y: 0.0,
        width: width as f32,
        height: height as f32,
    };
    let child = shared_test_support::layer_node(
        rect,
        ProjectiveTransform::identity(),
        GraphicsLayer {
            render_effect: Some(RenderEffect::runtime_shader(shader)),
            ..Default::default()
        },
        vec![support::solid_rect(
            rect,
            Color::from_rgba_u8(24, 60, 140, 255),
        )],
    );
    support::page_graph(width, height, vec![RenderNode::Layer(Box::new(child))])
}

#[test]
fn precompiled_metallib_and_spirv_render_identical_pixels_to_wgsl() {
    let (width, height) = (40_u32, 28_u32);
    let target = if cfg!(target_os = "macos") {
        PrecompileTarget::MacOsMetal
    } else {
        PrecompileTarget::VulkanSpirV
    };
    let wgsl_a = format!(
        "{RUNTIME_SHADER_PRELUDE_WGSL}\n\
         fn helper(v: f32) -> f32 {{ return clamp(v * 0.6 + 0.2, 0.0, 1.0); }}\n\
         @fragment fn effect_fs(input: VertexOutput) -> @location(0) vec4<f32> {{\n\
             let s = textureSample(input_texture, input_sampler, input.uv);\n\
             return vec4<f32>(helper(input.uv.x) * u[0].x, s.g, s.b, 1.0);\n\
         }}\n"
    );
    let wgsl_b = format!(
        "{RUNTIME_SHADER_PRELUDE_WGSL}\n\
         fn helper(v: f32) -> f32 {{ return clamp(v * 0.4 + 0.3, 0.0, 1.0); }}\n\
         @fragment fn effect_fs(input: VertexOutput) -> @location(0) vec4<f32> {{\n\
             let s = textureSample(input_texture, input_sampler, input.uv);\n\
             return vec4<f32>(s.r, helper(input.uv.y) * u[0].x, s.b, 1.0);\n\
         }}\n"
    );
    let tmp = parity_test_dir("precompiled_parity");
    let mut bundle = RuntimeShaderBundle::new("parity_test").with_target(target);
    bundle.add("a", &wgsl_a).add("b", &wgsl_b);
    let compiled = bundle.compile_in_memory(&tmp).expect("precompile bundle");
    drop(std::fs::remove_dir_all(&tmp));
    assert_eq!(compiled.len(), 2);

    let wgsl_frames: Vec<Vec<u8>> = {
        let mut renderer =
            support::headless_renderer().expect("GPU required for shader parity test");
        let supports = renderer
            .try_device()
            .is_some_and(|d| d.features().contains(wgpu::Features::PASSTHROUGH_SHADERS));
        if !supports {
            drop(renderer);
            return;
        }
        let frames = [&wgsl_a, &wgsl_b]
            .into_iter()
            .map(|wgsl| {
                let mut wgsl_shader = RuntimeShader::new(wgsl);
                wgsl_shader.set_float(0, 0.75);
                support::capture_graph(
                    &mut renderer,
                    &parity_scene(wgsl_shader, width, height),
                    width,
                    height,
                )
                .pixels
            })
            .collect();
        drop(renderer);
        frames
    };

    let _lock = support::gpu_test_lock();
    for (wgsl_pixels, (_, hash, pre)) in wgsl_frames.into_iter().zip(compiled) {
        let mut pre_renderer = support::LockedRenderer::beside_locked()
            .expect("second GPU renderer for precompiled parity test");
        let mut pre_shader = RuntimeShader::from_precompiled(hash, pre);
        pre_shader.set_float(0, 0.75);
        let pre_frame = support::capture_graph(
            &mut pre_renderer,
            &parity_scene(pre_shader, width, height),
            width,
            height,
        );
        drop(pre_renderer);

        assert_eq!(
            wgsl_pixels, pre_frame.pixels,
            "precompiled bytecode must match runtime WGSL pixels identically"
        );
    }
}

// An app ships the variant of its shader that it draws with. No module of the
// whole text is ever read, and the variant tells what the shader costs.
#[test]
fn a_small_shader_shipped_for_its_constants_alone_draws_in_one_submit() {
    use cranpose_render_wgpu::pipeline_disk_cache::{
        clear_registered_precompiled_shader_variants, register_precompiled_shader_variants,
    };

    let _lock = support::gpu_test_lock();
    let (width, height) = (400, 300);
    let target = if cfg!(target_os = "macos") {
        PrecompileTarget::MacOsMetal
    } else {
        PrecompileTarget::VulkanSpirV
    };
    let shader = |tint: &str| {
        let mut shader = RuntimeShader::new(&format!(
            "{RUNTIME_SHADER_PRELUDE_WGSL}
            override BRIGHT: f32 = 0.0;
            @fragment fn effect_fs(input: VertexOutput) -> @location(0) vec4<f32> {{
                return vec4<f32>(input.uv * BRIGHT, {tint}, 1.0);
            }}"
        ));
        shader.set_override("BRIGHT", 0.75);
        shader
    };
    let submits = |shader| {
        let mut renderer = support::LockedRenderer::compiling_in_background_beside_locked()
            .expect("the test needs a GPU");
        let scene = parity_scene(shader, width, height);
        let frame = support::capture_graph_settled(&mut renderer, &scene, width, height);
        let features = renderer.try_device().expect("device").features();
        let takes_modules = features.contains(wgpu::Features::PASSTHROUGH_SHADERS);
        let stats = renderer.last_frame_stats().expect("frame stats");
        drop(renderer);
        (takes_modules, stats.submit_count, frame.pixels)
    };
    let (takes_modules, read, _) = submits(shader("0.25"));
    if !takes_modules {
        return;
    }
    let shipped = shader("0.5");
    let mut bundle = RuntimeShaderBundle::new("constants_alone").with_target(target);
    bundle.add_runtime_shader("bright", &shipped);
    let dir = parity_test_dir("constants_alone");
    let compiled = bundle
        .compile_in_memory_bundle(&dir)
        .expect("the shader compiles");
    drop(std::fs::remove_dir_all(&dir));
    register_precompiled_shader_variants(
        compiled
            .variants
            .into_iter()
            .map(|(_, source, overrides, variant)| (source, overrides, variant)),
    );
    let (_, unread, picture) = submits(shipped);
    clear_registered_precompiled_shader_variants();
    assert!(
        support::distinct_colors(&picture) > 100,
        "the page shows the shader"
    );
    assert_eq!(unread, read, "the shader draws whole");
}

#[test]
fn precompiled_shader_persists_into_pipeline_cache_and_reloads_cleanly() {
    use std::ffi::OsStr;

    use cranpose_core::debug_toggles::{debug_toggle_os, set_debug_toggle_os};

    let _lock = support::gpu_test_lock();
    let (width, height) = (32_u32, 24_u32);
    let dir = parity_test_dir("precompiled_cache");
    let cache_path = dir.join("pipeline-cache.bin");

    let prev_file = debug_toggle_os("CRANPOSE_PIPELINE_CACHE_FILE");
    let prev_enabled = debug_toggle_os("CRANPOSE_PIPELINE_DISK_CACHE");
    set_debug_toggle_os("CRANPOSE_PIPELINE_DISK_CACHE", Some(OsStr::new("1")));
    set_debug_toggle_os("CRANPOSE_PIPELINE_CACHE_FILE", Some(cache_path.as_os_str()));

    let target = if cfg!(target_os = "macos") {
        PrecompileTarget::MacOsMetal
    } else {
        PrecompileTarget::VulkanSpirV
    };
    let wgsl = format!(
        "{RUNTIME_SHADER_PRELUDE_WGSL}\n\
         @fragment fn effect_fs(input: VertexOutput) -> @location(0) vec4<f32> {{\n\
             return vec4<f32>(input.uv.x * u[0].x, input.uv.y, 0.4, 1.0);\n\
         }}\n"
    );
    let mut bundle = RuntimeShaderBundle::new("cache_roundtrip").with_target(target);
    bundle.add("only", &wgsl);
    let compiled = bundle.compile_in_memory(&dir).expect("precompile");
    let (_, hash, pre) = compiled[0].clone();

    let first_pixels = {
        let mut renderer = support::LockedRenderer::beside_locked().expect("GPU required");
        let supports_both = renderer.try_device().is_some_and(|d| {
            d.features().contains(wgpu::Features::PIPELINE_CACHE)
                && d.features().contains(wgpu::Features::PASSTHROUGH_SHADERS)
        });
        if !supports_both {
            drop(renderer);
            set_debug_toggle_os("CRANPOSE_PIPELINE_CACHE_FILE", prev_file.as_deref());
            set_debug_toggle_os("CRANPOSE_PIPELINE_DISK_CACHE", prev_enabled.as_deref());
            drop(std::fs::remove_dir_all(&dir));
            return;
        }
        let mut shader = RuntimeShader::from_precompiled(hash, pre.clone());
        shader.set_float(0, 0.8);
        support::capture_graph(
            &mut renderer,
            &parity_scene(shader, width, height),
            width,
            height,
        )
        .pixels
    };

    let saved = std::fs::read(&cache_path).expect("pipeline-cache.bin persisted on drop");
    assert!(
        saved.len() > 2048,
        "expected non-empty binary pipeline cache blob, got only {} B",
        saved.len()
    );
    #[cfg(target_os = "macos")]
    assert!(
        saved.windows(4).any(|w| w == b"MTLB"),
        "expected serialized MTLBinaryArchive (MTLB) inside pipeline-cache.bin"
    );

    let second_pixels = {
        let mut renderer = support::LockedRenderer::beside_locked().expect("second GPU renderer");
        let mut shader = RuntimeShader::from_precompiled(hash, pre);
        shader.set_float(0, 0.8);
        support::capture_graph(
            &mut renderer,
            &parity_scene(shader, width, height),
            width,
            height,
        )
        .pixels
    };

    set_debug_toggle_os("CRANPOSE_PIPELINE_CACHE_FILE", prev_file.as_deref());
    set_debug_toggle_os("CRANPOSE_PIPELINE_DISK_CACHE", prev_enabled.as_deref());
    drop(std::fs::remove_dir_all(&dir));

    assert_eq!(first_pixels, second_pixels);
}

#[cfg(target_os = "macos")]
fn reference_metal_arch_and_pixels(
    width: u32,
    height: u32,
    wgsl: &str,
) -> Option<(String, Vec<u8>)> {
    use cranpose_render_wgpu::pipeline_disk_cache::metal_gpu_architecture;

    let mut ref_renderer = support::LockedRenderer::beside_locked().expect("GPU required");
    let arch = ref_renderer
        .try_device()
        .filter(|d| {
            d.features()
                .contains(wgpu::Features::PIPELINE_CACHE | wgpu::Features::PASSTHROUGH_SHADERS)
        })
        .and_then(metal_gpu_architecture);
    let Some(arch) = arch else {
        drop(ref_renderer);
        return None;
    };
    let mut wgsl_shader = RuntimeShader::new(wgsl);
    wgsl_shader.set_float(0, 0.9);
    let pixels = support::capture_graph(
        &mut ref_renderer,
        &parity_scene(wgsl_shader, width, height),
        width,
        height,
    )
    .pixels;
    drop(ref_renderer);
    Some((arch, pixels))
}

#[cfg(target_os = "macos")]
#[test]
fn offline_metal_binary_archive_hits_on_cold_start_without_placeholder() {
    use std::ffi::OsStr;

    use cranpose_core::debug_toggles::{debug_toggle_os, set_debug_toggle_os};
    use cranpose_render_wgpu::pipeline_disk_cache::{
        clear_prebuilt_metal_archives, prebuilt_metal_archive_stats,
        register_prebuilt_metal_archive,
    };

    let _lock = support::gpu_test_lock();
    let (width, height) = (40_u32, 28_u32);
    let wgsl = format!(
        "{RUNTIME_SHADER_PRELUDE_WGSL}\n\
         @fragment fn effect_fs(input: VertexOutput) -> @location(0) vec4<f32> {{\n\
             let s = textureSample(input_texture, input_sampler, input.uv);\n\
             return vec4<f32>(input.uv.x * u[0].x, input.uv.y * 0.5 + 0.25, s.b, 1.0);\n\
         }}\n"
    );
    let Some((gpu_arch, wgsl_pixels)) = reference_metal_arch_and_pixels(width, height, &wgsl)
    else {
        return;
    };

    let dir = parity_test_dir("offline_metal_archive");
    let cache_path = dir.join("cold-pipeline-cache.bin");

    let mut bundle = RuntimeShaderBundle::new("offline_native_test")
        .with_target(PrecompileTarget::MacOsMetal)
        .with_apple_gpu_archs(&[gpu_arch.as_str()]);
    bundle.add("native", &wgsl);
    let compiled = bundle
        .compile_in_memory_bundle(&dir)
        .expect("compile metallib + offline metal-tt binary archive");
    let archive_path = compiled
        .binary_archive
        .expect("metal-tt must produce a native binary archive on macOS");
    let (_, hash, pre) = compiled.shaders[0].clone();
    assert!(pre.metal_binary_archive);

    let prev_file = debug_toggle_os("CRANPOSE_PIPELINE_CACHE_FILE");
    let prev_enabled = debug_toggle_os("CRANPOSE_PIPELINE_DISK_CACHE");
    set_debug_toggle_os("CRANPOSE_PIPELINE_DISK_CACHE", Some(OsStr::new("1")));
    set_debug_toggle_os("CRANPOSE_PIPELINE_CACHE_FILE", Some(cache_path.as_os_str()));
    clear_prebuilt_metal_archives();
    register_prebuilt_metal_archive(archive_path, &[gpu_arch.as_str()]);

    let (cold_pixels, awaited_pipelines, hits, misses) = {
        use cranpose_render_common::Renderer as _;

        let mut cold_renderer = support::LockedRenderer::beside_locked_compiling_in_background()
            .expect("cold background-compiling renderer");
        let mut shader = RuntimeShader::from_precompiled(hash, pre);
        shader.set_float(0, 0.9);
        let frame = support::capture_graph(
            &mut cold_renderer,
            &parity_scene(shader, width, height),
            width,
            height,
        );
        let (hits, misses) = prebuilt_metal_archive_stats();
        (frame.pixels, cold_renderer.awaits_pipelines(), hits, misses)
    };

    clear_prebuilt_metal_archives();
    set_debug_toggle_os("CRANPOSE_PIPELINE_CACHE_FILE", prev_file.as_deref());
    set_debug_toggle_os("CRANPOSE_PIPELINE_DISK_CACHE", prev_enabled.as_deref());
    drop(std::fs::remove_dir_all(&dir));

    assert!(
        !awaited_pipelines,
        "offline native Metal binary archive must render Frame 0 without queueing a compile"
    );
    assert!(
        hits >= 1 && misses == 0,
        "expected >= 1 FailOnBinaryArchiveMiss hit and 0 misses from offline archive, got ({hits}, {misses})"
    );
    assert_eq!(wgsl_pixels, cold_pixels);
}

#[cfg(target_os = "macos")]
fn offscreen_grid_scene(mut base: RuntimeShader, size: u32, cell: u32, offset: f32) -> LayerNode {
    use cranpose_render_common::graph::CachePolicy;
    use cranpose_ui_graphics::{CompositingStrategy, ShaderPlaceholder};

    base.set_position_independent(true);
    base.set_placeholder(Some(ShaderPlaceholder {
        color: Color(1.0, 0.0, 0.0, 1.0),
        shape: None,
    }));
    let children = (0..16_u32)
        .map(|idx| {
            let mut s = base.clone();
            s.set_float4(0, offset + (idx as f32 + 0.5) / 32.0, 0.0, 0.0, 0.0);
            let mut node = shared_test_support::layer_node(
                Rect::from_size(cranpose_ui_graphics::Size::new(cell as f32, cell as f32)),
                ProjectiveTransform::translation(
                    ((idx % 4) * cell) as f32,
                    ((idx / 4) * cell) as f32,
                ),
                GraphicsLayer {
                    render_effect: Some(RenderEffect::runtime_shader(s)),
                    compositing_strategy: CompositingStrategy::Offscreen,
                    ..Default::default()
                },
                Vec::new(),
            );
            node.isolation.explicit_offscreen = true;
            node.cache_policy = CachePolicy::Offscreen;
            RenderNode::Layer(Box::new(node))
        })
        .collect();
    support::page_graph(size, size, children)
}

#[cfg(target_os = "macos")]
#[test]
fn offline_metal_binary_archive_fills_offscreen_grid_on_frame_zero() {
    use cranpose_render_common::Renderer as _;
    use cranpose_render_wgpu::pipeline_disk_cache::{
        clear_prebuilt_metal_archives, register_prebuilt_metal_archive,
    };

    let _lock = support::gpu_test_lock();
    let (size, cell) = (96_u32, 24_u32);
    let Some(gpu_arch) = probe_metal_archive_arch() else {
        return;
    };

    let wgsl = format!(
        "{RUNTIME_SHADER_PRELUDE_WGSL}\n\
         @fragment fn effect_fs(input: VertexOutput) -> @location(0) vec4<f32> {{\n\
             return vec4<f32>(0.1, u[0].x, 0.9, 1.0);\n\
         }}\n"
    );
    let dir = parity_test_dir("offline_grid");
    let mut bundle = RuntimeShaderBundle::new("offline_grid_test")
        .with_target(PrecompileTarget::MacOsMetal)
        .with_apple_gpu_archs(&[gpu_arch.as_str()]);
    bundle.add("grid", &wgsl);
    let compiled = bundle.compile_in_memory_bundle(&dir).expect("precompile");
    let archive_path = compiled.binary_archive.expect("offline binary archive");
    let (_, hash, pre) = compiled.shaders[0].clone();
    let shader = RuntimeShader::from_precompiled(hash, pre);
    let grid_a = offscreen_grid_scene(shader.clone(), size, cell, 0.0);
    let grid_b = offscreen_grid_scene(shader, size, cell, 0.5);

    clear_prebuilt_metal_archives();
    register_prebuilt_metal_archive(archive_path, &[gpu_arch.as_str()]);
    let (cold_fills, switch_fills, switch_placeholders, switch_awaits) = {
        let mut renderer = support::LockedRenderer::beside_locked_compiling_in_background()
            .expect("cold background-compiling renderer");
        support::capture_graph(&mut renderer, &grid_a, size, size);
        let cold_fills = renderer
            .last_frame_stats()
            .expect("stats")
            .layer_cache_misses;
        support::capture_graph_settled(&mut renderer, &grid_a, size, size);
        // Simulate an idle gap before switching to a brand-new 16-cell material.
        #[expect(
            clippy::disallowed_methods,
            reason = "test simulates real idle gap between frames"
        )]
        std::thread::sleep(std::time::Duration::from_millis(35));
        support::capture_graph(&mut renderer, &grid_b, size, size);
        let stats = renderer.last_frame_stats().expect("stats");
        (
            cold_fills,
            stats.layer_cache_misses,
            stats.placeholder_draws,
            renderer.awaits_pipelines(),
        )
    };
    clear_prebuilt_metal_archives();
    drop(std::fs::remove_dir_all(&dir));

    assert_eq!(
        cold_fills, 16,
        "cold Frame 0 must fill all 16 prebuilt offscreen shaders at once"
    );
    assert_eq!(
        switch_fills, 16,
        "switching to a new material after an idle gap must fill all 16 shaders on Frame 0"
    );
    assert_eq!(
        switch_placeholders, 0,
        "switching materials with offline Metal archive must draw 0 placeholders"
    );
    assert!(
        !switch_awaits,
        "switching materials must not wait on any background pipeline compile"
    );
}

fn liquid_glass_test_shader(tail: f32, width: u32, height: u32) -> RuntimeShader {
    use cranpose_ui_graphics::{
        GLASS_ACTIVITY_UNIFORM, GLASS_EFFECT_DENSITY_UNIFORM, GLASS_MENISCUS_ABSORPTION_UNIFORM,
        GLASS_REFRACTION_CURVE_UNIFORM, GLASS_TAIL_UNIFORM, GLASS_TRANSMISSION_REFRACTION_UNIFORM,
        LIQUID_GLASS_WGSL, specialize_liquid_glass,
    };

    let (w, h) = (width as f32, height as f32);
    let mut shader = RuntimeShader::new(LIQUID_GLASS_WGSL);
    shader.set_float2(0, w, h);
    shader.set_float2(2, w * 0.5, h * 0.5);
    shader.set_float2(4, w - 8.0, h - 8.0);
    shader.set_float(6, 12.0);
    shader.set_float(9, 0.34);
    shader.set_float(GLASS_REFRACTION_CURVE_UNIFORM, 0.25);
    shader.set_float(11, 0.7);
    shader.set_float4(14, 0.9, 0.95, 1.0, 0.16);
    shader.set_float(18, 1.1);
    shader.set_float(20, 0.05);
    shader.set_float(21, 0.5);
    shader.set_float(24, 1.0);
    shader.set_float(GLASS_TRANSMISSION_REFRACTION_UNIFORM, 1.0);
    shader.set_float(GLASS_EFFECT_DENSITY_UNIFORM, 1.0);
    shader.set_float(GLASS_MENISCUS_ABSORPTION_UNIFORM, 1.0);
    shader.set_float(GLASS_ACTIVITY_UNIFORM, 1.0);
    shader.set_position_independent(true);
    shader.set_float(GLASS_TAIL_UNIFORM, tail);
    specialize_liquid_glass(&mut shader);
    shader
}

fn liquid_glass_backdrop(effect: Option<RenderEffect>, width: u32, height: u32) -> LayerNode {
    let full = Rect {
        x: 0.0,
        y: 0.0,
        width: width as f32,
        height: height as f32,
    };
    let half = Rect {
        x: 0.0,
        y: 0.0,
        width: (width / 2) as f32,
        height: height as f32,
    };
    let right = Rect {
        x: (width / 2) as f32,
        y: 0.0,
        width: (width / 2) as f32,
        height: height as f32,
    };
    let child = shared_test_support::layer_node(
        full,
        ProjectiveTransform::identity(),
        GraphicsLayer {
            render_effect: effect,
            ..Default::default()
        },
        vec![
            support::solid_rect(half, Color::from_rgba_u8(210, 80, 48, 255)),
            support::solid_rect(right, Color::from_rgba_u8(36, 128, 214, 255)),
        ],
    );
    support::page_graph(width, height, vec![RenderNode::Layer(Box::new(child))])
}

fn liquid_glass_scene(shader: RuntimeShader, width: u32, height: u32) -> LayerNode {
    liquid_glass_backdrop(Some(RenderEffect::runtime_shader(shader)), width, height)
}

#[test]
fn precompiled_specialized_liquid_glass_matches_wgsl_pixels() {
    use std::ffi::OsStr;

    use cranpose_core::debug_toggles::{debug_toggle_os, set_debug_toggle_os};

    let _lock = support::gpu_test_lock();
    let (width, height) = (48_u32, 36_u32);
    let prev_no_fold = debug_toggle_os("CRANPOSE_NO_SHADER_FOLD");

    let cases = [0.0, 12.0].map(|tail| {
        let shader = liquid_glass_test_shader(tail, width, height);
        assert_ne!(
            shader.overrides_hash(),
            0,
            "specialized Liquid Glass must carry non-empty overrides (tail={tail})"
        );
        (tail, liquid_glass_scene(shader, width, height))
    });

    // Built-in framework precompiled variants (default path), reusing one renderer.
    set_debug_toggle_os("CRANPOSE_NO_SHADER_FOLD", None);
    let precompiled_frames: Vec<_> = {
        let mut renderer = support::LockedRenderer::beside_locked().expect("GPU required");
        cases
            .iter()
            .map(|(_, scene)| support::capture_graph(&mut renderer, scene, width, height).pixels)
            .collect()
    };

    // Pure runtime WGSL reference: no precompiled variant and no runtime folding.
    set_debug_toggle_os("CRANPOSE_NO_SHADER_FOLD", Some(OsStr::new("1")));
    let wgsl_frames: Vec<_> = {
        let mut renderer = support::LockedRenderer::beside_locked().expect("GPU required");
        cases
            .iter()
            .map(|(_, scene)| support::capture_graph(&mut renderer, scene, width, height).pixels)
            .collect()
    };

    set_debug_toggle_os("CRANPOSE_NO_SHADER_FOLD", prev_no_fold.as_deref());

    for (((tail, _), wgsl_pixels), precompiled_pixels) in
        cases.iter().zip(&wgsl_frames).zip(&precompiled_frames)
    {
        assert_eq!(
            wgsl_pixels, precompiled_pixels,
            "precompiled Liquid Glass (tail={tail}) must match runtime WGSL pixels identically"
        );
    }
}

#[cfg(target_os = "macos")]
fn probe_metal_archive_arch() -> Option<String> {
    use cranpose_render_wgpu::pipeline_disk_cache::metal_gpu_architecture;

    let probe = support::LockedRenderer::beside_locked().expect("GPU required");
    let arch = probe
        .try_device()
        .filter(|d| {
            d.features()
                .contains(wgpu::Features::PIPELINE_CACHE | wgpu::Features::PASSTHROUGH_SHADERS)
        })
        .and_then(metal_gpu_architecture);
    drop(probe);
    arch
}

#[cfg(target_os = "macos")]
fn capture_cold_liquid_glass_pair(
    width: u32,
    height: u32,
    plain_scene: &LayerNode,
    popover_scene: &LayerNode,
) -> (Vec<u8>, Vec<u8>, bool, bool, u32, (u64, u64)) {
    use cranpose_render_common::Renderer as _;
    use cranpose_render_wgpu::pipeline_disk_cache::prebuilt_metal_archive_stats;

    let plain_backdrop = liquid_glass_backdrop(None, width, height);
    let mut cold_renderer = support::LockedRenderer::beside_locked_compiling_in_background()
        .expect("cold background-compiling renderer");
    // Settle the plain two-rect backdrop's shape pipeline first so
    // `awaits_pipelines()` isolates the Liquid Glass shaders themselves.
    support::capture_graph_settled(&mut cold_renderer, &plain_backdrop, width, height);
    let f0 = support::capture_graph(&mut cold_renderer, plain_scene, width, height);
    let awaits_plain = cold_renderer.awaits_pipelines();
    let p0 = cold_renderer
        .last_frame_stats()
        .expect("frame stats")
        .placeholder_draws;
    let f1 = support::capture_graph(&mut cold_renderer, popover_scene, width, height);
    let awaits_popover = cold_renderer.awaits_pipelines();
    let p1 = cold_renderer
        .last_frame_stats()
        .expect("frame stats")
        .placeholder_draws;
    drop(cold_renderer);
    (
        f0.pixels,
        f1.pixels,
        awaits_plain,
        awaits_popover,
        p0 + p1,
        prebuilt_metal_archive_stats(),
    )
}

#[cfg(target_os = "macos")]
#[test]
fn offline_metal_binary_archive_hits_for_specialized_liquid_glass() {
    use std::ffi::OsStr;

    use cranpose_core::debug_toggles::{debug_toggle_os, set_debug_toggle_os};
    use cranpose_render_wgpu::pipeline_disk_cache::{
        clear_prebuilt_metal_archives, clear_registered_precompiled_shader_variants,
        register_prebuilt_metal_archive, register_precompiled_shader_variants,
    };

    let _lock = support::gpu_test_lock();
    let (width, height) = (64_u32, 48_u32);
    let Some(gpu_arch) = probe_metal_archive_arch() else {
        return;
    };

    let dir = parity_test_dir("liquid_glass_metal_tt");
    let cache_path = dir.join("cold-glass-cache.bin");

    let mut bundle = RuntimeShaderBundle::new("framework_glass_offline")
        .with_target(PrecompileTarget::MacOsMetal)
        .with_apple_gpu_archs(&[gpu_arch.as_str()]);
    let [plain, popover] = [0.0, 12.0].map(|tail| liquid_glass_test_shader(tail, width, height));
    bundle.add_runtime_shader("plain", &plain);
    bundle.add_runtime_shader("popover", &popover);
    let compiled = bundle
        .compile_in_memory_bundle(&dir)
        .expect("compile the glasses + offline metal-tt binary archive");
    let archive_path = compiled
        .binary_archive
        .expect("metal-tt must produce a binary archive for the glasses");

    let plain_scene = liquid_glass_scene(plain, width, height);
    let popover_scene = liquid_glass_scene(popover, width, height);

    let prev_file = debug_toggle_os("CRANPOSE_PIPELINE_CACHE_FILE");
    let prev_enabled = debug_toggle_os("CRANPOSE_PIPELINE_DISK_CACHE");
    let prev_no_fold = debug_toggle_os("CRANPOSE_NO_SHADER_FOLD");

    set_debug_toggle_os("CRANPOSE_NO_SHADER_FOLD", Some(OsStr::new("1")));
    let (ref_plain, ref_popover) = {
        let mut renderer = support::LockedRenderer::beside_locked().expect("GPU required");
        (
            support::capture_graph(&mut renderer, &plain_scene, width, height).pixels,
            support::capture_graph(&mut renderer, &popover_scene, width, height).pixels,
        )
    };

    set_debug_toggle_os("CRANPOSE_NO_SHADER_FOLD", None);
    set_debug_toggle_os("CRANPOSE_PIPELINE_DISK_CACHE", Some(OsStr::new("1")));
    set_debug_toggle_os("CRANPOSE_PIPELINE_CACHE_FILE", Some(cache_path.as_os_str()));
    clear_prebuilt_metal_archives();
    clear_registered_precompiled_shader_variants();
    register_prebuilt_metal_archive(archive_path, &[gpu_arch.as_str()]);
    register_precompiled_shader_variants(
        compiled
            .variants
            .into_iter()
            .map(|(_, source_hash, overrides_hash, pre)| (source_hash, overrides_hash, pre)),
    );

    let (cold_plain, cold_popover, awaits_plain, awaits_popover, placeholders, stats) =
        capture_cold_liquid_glass_pair(width, height, &plain_scene, &popover_scene);

    clear_registered_precompiled_shader_variants();
    clear_prebuilt_metal_archives();
    set_debug_toggle_os("CRANPOSE_PIPELINE_CACHE_FILE", prev_file.as_deref());
    set_debug_toggle_os("CRANPOSE_PIPELINE_DISK_CACHE", prev_enabled.as_deref());
    set_debug_toggle_os("CRANPOSE_NO_SHADER_FOLD", prev_no_fold.as_deref());
    drop(std::fs::remove_dir_all(&dir));

    assert!(
        !awaits_plain && !awaits_popover,
        "offline metal-tt archive must render specialized Liquid Glass on Frame 0 without queueing a compile (awaits_plain={awaits_plain}, awaits_popover={awaits_popover}, placeholders={placeholders}, stats={stats:?})"
    );
    assert_eq!(
        placeholders, 0,
        "offline metal-tt archive must draw 0 placeholders for Liquid Glass"
    );
    assert!(
        stats.0 >= 2 && stats.1 == 0,
        "expected >= 2 FailOnBinaryArchiveMiss hits and 0 misses for Liquid Glass, got {stats:?}"
    );
    assert_eq!(ref_plain, cold_plain);
    assert_eq!(ref_popover, cold_popover);
}

#[test]
fn precompiled_webgpu_folded_wgsl_matches_runtime_wgsl_pixels() {
    use std::ffi::OsStr;

    use cranpose_core::debug_toggles::{debug_toggle_os, set_debug_toggle_os};

    let _lock = support::gpu_test_lock();
    let (width, height) = (64_u32, 48_u32);
    let dir = parity_test_dir("web_wgsl_parity");
    let mut bundle =
        RuntimeShaderBundle::new("web_wgsl_parity").with_target(PrecompileTarget::WebWgsl);
    let reference_shader = liquid_glass_test_shader(0.0, width, height);
    bundle.add_specialized(
        "glass",
        cranpose_ui_graphics::LIQUID_GLASS_WGSL,
        reference_shader.overrides(),
    );
    let compiled = bundle
        .compile_in_memory_bundle(&dir)
        .expect("emit pre-folded WebGPU WGSL");
    drop(std::fs::remove_dir_all(&dir));
    let folded_wgsl = compiled.variants[0]
        .3
        .wgsl
        .as_deref()
        .expect("WebWgsl variant must include folded WGSL text");

    // Build an unspecialized RuntimeShader from the emitted compact WGSL (no
    // override constants), mirroring what WebGPU passes to `createShaderModule`.
    let mut web_shader = RuntimeShader::new(folded_wgsl);
    for (idx, &val) in reference_shader.uniforms().iter().enumerate() {
        if val != 0.0 {
            web_shader.set_float(idx, val);
        }
    }
    web_shader.set_position_independent(true);

    let prev_no_fold = debug_toggle_os("CRANPOSE_NO_SHADER_FOLD");
    set_debug_toggle_os("CRANPOSE_NO_SHADER_FOLD", Some(OsStr::new("1")));
    let ref_pixels = {
        let mut renderer = support::LockedRenderer::beside_locked().expect("GPU required");
        support::capture_graph(
            &mut renderer,
            &liquid_glass_scene(reference_shader, width, height),
            width,
            height,
        )
        .pixels
    };
    set_debug_toggle_os("CRANPOSE_NO_SHADER_FOLD", prev_no_fold.as_deref());

    let web_pixels = {
        let mut renderer = support::LockedRenderer::beside_locked().expect("GPU required");
        support::capture_graph(
            &mut renderer,
            &liquid_glass_scene(web_shader, width, height),
            width,
            height,
        )
        .pixels
    };

    assert_eq!(
        ref_pixels, web_pixels,
        "pre-folded WebGPU WGSL must render byte-identical pixels to original LIQUID_GLASS_WGSL"
    );
}
