// A frame reads what a new runtime shader's module tells of it without
// parsing the module itself: a background thread parses it with the
// shader's pipeline. Until then the layer shows the stand-in that it shows
// when its shader declares the same facts.

use std::time::Duration;

use cranpose_core::NodeId;
use cranpose_render_common::{
    Renderer,
    graph::{CachePolicy, LayerNode, ProjectiveTransform, RenderNode},
};
use cranpose_render_wgpu::{CompileHoldGuard, pipeline_disk_cache::runtime_modules_created};
use cranpose_ui_graphics::{
    Color, GraphicsLayer, RUNTIME_SHADER_PRELUDE_WGSL, Rect, RenderEffect, RuntimeShader,
    ShaderPlaceholder,
};

use crate::{
    shared_test_support,
    support::{self, LockedRenderer},
};

const SIZE: u32 = support::SIZE;

#[derive(Clone, Copy, Debug)]
struct Case {
    layer: Layer,
    content: bool,
    placeholder: bool,
    // Whether the fragment stage reads the pixel position.
    reads_position: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Layer {
    Shaded,
    Translucent,
    // Its shaded pixels are kept across frames.
    Kept,
    // It shades what lies behind it.
    Backdrop,
}

fn rect(x: f32, y: f32, width: f32, height: f32) -> Rect {
    Rect {
        x,
        y,
        width,
        height,
    }
}

// A shader of `case` in a source of its own, since a device keeps the facts
// of every source it parsed.
fn shader(case: Case, name: &str) -> RuntimeShader {
    let shade = if case.reads_position {
        "input.position.x / 128.0"
    } else {
        "input.uv.x"
    };
    let mut shader = RuntimeShader::new(&format!(
        "{RUNTIME_SHADER_PRELUDE_WGSL}
         // {name} {case:?} {}
         @fragment fn effect_fs(input: VertexOutput) -> @location(0) vec4<f32> {{
             let under = textureSample(input_texture, input_sampler, input.uv);
             return vec4<f32>({shade}, under.g, 0.4, 1.0);
         }}",
        std::process::id()
    ));
    shader.set_placeholder(case.placeholder.then_some(ShaderPlaceholder {
        color: Color(1.0, 0.0, 0.0, 1.0),
        shape: None,
    }));
    shader
}

fn page(case: Case, shader: RuntimeShader) -> LayerNode {
    let content = if case.content {
        vec![support::solid_rect(
            rect(8.0, 8.0, 40.0, 24.0),
            Color(0.1, 0.9, 0.3, 1.0),
        )]
    } else {
        Vec::new()
    };
    let effect = Some(RenderEffect::runtime_shader(shader));
    let mut graphics = GraphicsLayer::default();
    match case.layer {
        Layer::Backdrop => graphics.backdrop_effect = effect,
        Layer::Shaded | Layer::Kept => graphics.render_effect = effect,
        Layer::Translucent => {
            graphics.render_effect = effect;
            graphics.alpha = 0.5;
        }
    }
    let mut pane = shared_test_support::layer_node(
        rect(0.0, 0.0, 64.0, 48.0),
        ProjectiveTransform::translation(20.0, 30.0),
        graphics,
        content,
    );
    if case.layer == Layer::Kept {
        pane.node_id = Some(NodeId(7_600));
        pane.cache_policy = CachePolicy::Offscreen;
    }
    let page = vec![
        support::solid_rect(rect(4.0, 4.0, 60.0, 60.0), Color(0.9, 0.7, 0.1, 1.0)),
        RenderNode::Layer(Box::new(pane)),
    ];
    support::page_graph(SIZE, SIZE, page)
}

// Draws `graph` in a renderer that has every pipeline but its shader's: a
// frame while the compiler starts no build, and the frame once none waits,
// with the number of frames until then.
fn launch(case: Case, graph: &LayerNode) -> (Vec<u8>, Vec<u8>, usize) {
    let mut renderer = support::headless_renderer_compiling_in_background().expect("GPU required");
    let mut warm = shader(case, "warm");
    warm.set_position_independent(!case.reads_position);
    support::settled_capture(&mut renderer, &page(case, warm));

    let hold = CompileHoldGuard::install();
    let parsed = runtime_modules_created();
    let held = support::capture_graph(&mut renderer, graph, SIZE, SIZE).pixels;
    assert_eq!(
        runtime_modules_created(),
        parsed,
        "{case:?}: a frame parsed a shader"
    );
    assert!(renderer.awaits_pipelines(), "{case:?}: the frame is final");
    drop(hold);

    for frames in 1..=8 {
        assert!(
            renderer.wait_for_background_pipelines(Duration::from_secs(30)),
            "{case:?}: the pipelines never landed"
        );
        let landed = support::capture_graph(&mut renderer, graph, SIZE, SIZE).pixels;
        if !renderer.awaits_pipelines() && !renderer.needs_frame_warmup() {
            return (held, landed, frames);
        }
    }
    panic!("{case:?}: the page never settled");
}

fn assert_landed_as_built_in_place(case: Case, graph: &LayerNode, landed: &[u8]) {
    let mut reference = LockedRenderer::beside_locked().expect("reference renderer");
    support::assert_same_bytes(
        &format!("{case:?}: the page once its shader landed"),
        SIZE,
        landed,
        &support::settled_capture(&mut reference, graph),
    );
}

#[test]
fn a_new_shader_shows_the_same_frames_whether_its_facts_are_declared_or_parsed() {
    for (layer, content, placeholder) in [
        (Layer::Shaded, false, false),
        (Layer::Shaded, false, true),
        (Layer::Shaded, true, false),
        (Layer::Shaded, true, true),
        (Layer::Translucent, true, true),
        (Layer::Kept, false, true),
        (Layer::Kept, true, true),
        (Layer::Backdrop, false, true),
    ] {
        let case = Case {
            layer,
            content,
            placeholder,
            reads_position: false,
        };
        let graph = page(case, shader(case, "parsed"));
        let (held, landed, frames) = launch(case, &graph);
        let mut declaring = shader(case, "declared");
        declaring.set_position_independent(true);
        let (declared_held, _, declared_frames) = launch(case, &page(case, declaring));
        support::assert_same_bytes(
            &format!("{case:?}: the page while its shader compiles"),
            SIZE,
            &held,
            &declared_held,
        );
        assert!(
            frames <= declared_frames,
            "{case:?}: settled after {frames} frames, {declared_frames} with declared facts"
        );
        assert_landed_as_built_in_place(case, &graph, &landed);
    }
}

#[test]
fn a_new_shader_that_reads_the_pixel_position_is_parsed_away_from_the_frame() {
    for content in [false, true] {
        let case = Case {
            layer: Layer::Shaded,
            content,
            placeholder: true,
            reads_position: true,
        };
        let graph = page(case, shader(case, "parsed"));
        let (_, landed, _) = launch(case, &graph);
        assert_landed_as_built_in_place(case, &graph, &landed);
    }
}

// With no compiler thread a frame builds what it draws with. It parses the
// shader before it plans the layer, so the layer takes no pipeline that a
// declaring shader does without.
#[cfg(feature = "test-support")]
#[test]
fn a_shader_that_its_frame_builds_takes_no_more_pipelines_than_a_declaring_one() {
    use cranpose_render_wgpu::{
        WorkerSpawnFailureGuard, pipelines_created, pipelines_created_off_frame,
    };

    // The pipelines of the plan without facts are among those that some
    // tests request at a launch.
    if support::run_without_requested_warm_ups(
        "shader_facts_while_compiling::a_shader_that_its_frame_builds_takes_no_more_pipelines_than_a_declaring_one",
    ) {
        return;
    }
    let _lock = support::gpu_test_lock();
    let _no_threads = WorkerSpawnFailureGuard::install();
    for layer in [Layer::Shaded, Layer::Kept] {
        let case = Case {
            layer,
            content: true,
            placeholder: false,
            reads_position: false,
        };
        let [parsed, declared] = ["parsed alone", "declared alone"].map(|name| {
            let mut shader = shader(case, name);
            if name == "declared alone" {
                shader.set_position_independent(true);
            }
            let mut renderer =
                LockedRenderer::compiling_in_background_beside_locked().expect("GPU required");
            let built = || pipelines_created() + pipelines_created_off_frame();
            let before = built();
            let pixels = support::settled_capture(&mut renderer, &page(case, shader));
            let taken = built() - before;
            drop(renderer);
            (pixels, taken)
        });
        support::assert_same_bytes(&format!("{case:?}"), SIZE, &parsed.0, &declared.0);
        assert_eq!(parsed.1, declared.1, "{case:?}: pipelines built");
    }
}
