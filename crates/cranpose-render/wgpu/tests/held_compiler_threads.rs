// The compiler's threads share the shader stages that they fold.

use std::time::{Duration, Instant};

use cranpose_render_common::graph::LayerNode;
use cranpose_render_wgpu::{
    CompileHoldGuard, CompileHoldPoint, background_compiles_in_flight, pipelines_created,
    pipelines_created_off_frame, shader_stages_folded,
};
use cranpose_ui_graphics::{BlendMode, Brush, Color, CornerRadii, DrawPrimitive, Rect};

use crate::{
    second_start_invariance::{
        HEIGHT as SCENE_HEIGHT, WIDTH as SCENE_WIDTH, device_without_driver_cache, six_shader_scene,
    },
    support,
};

const WIDTH: u32 = 96;
const HEIGHT: u32 = 64;
const SCENE: (u32, u32) = (SCENE_WIDTH, SCENE_HEIGHT);
const LANDING: Duration = Duration::from_secs(30);

pub(crate) fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + LANDING;
    while !done() {
        assert!(Instant::now() < deadline, "{what}");
        support::pause(Duration::from_millis(2));
    }
}

// One card, whose pipelines in two blend modes share the shader stages that no
// other part of the page has.
fn card(blend_mode: BlendMode) -> LayerNode {
    let card = DrawPrimitive::RoundRect {
        rect: Rect {
            x: 10.0,
            y: 10.0,
            width: 60.0,
            height: 40.0,
        },
        brush: Brush::horizontal_gradient(
            vec![Color(0.2, 0.5, 0.9, 0.5), Color(0.9, 0.4, 0.1, 0.5)],
            10.0,
            70.0,
        ),
        radii: CornerRadii::uniform(8.0),
        stroke: None,
    };
    let primitive = DrawPrimitive::Blend {
        primitive: Box::new(card),
        blend_mode,
    };
    support::page_graph(WIDTH, HEIGHT, vec![support::draw_node(primitive, None)])
}

// Draws the card in two blend modes with a renderer of its own, the second
// one while a compiler thread stands inside the fold of the first one's
// stage. `meanwhile` runs between the two.
fn stages_folded(meanwhile: impl FnOnce(&mut support::LockedRenderer)) -> u64 {
    let mut renderer =
        support::LockedRenderer::compiling_in_background_beside_locked().expect("GPU required");
    assert!(
        renderer.wait_for_background_pipelines(LANDING),
        "the pipelines never landed"
    );
    let before = shader_stages_folded();
    let hold = CompileHoldGuard::install_at(CompileHoldPoint::Fold, 1);
    support::capture_graph(&mut renderer, &card(BlendMode::SrcOver), WIDTH, HEIGHT);
    wait_until("no thread folds a stage", || hold.held_builds() == 1);
    meanwhile(&mut renderer);
    let second = card(BlendMode::Src);
    support::capture_graph(&mut renderer, &second, WIDTH, HEIGHT);
    drop(hold);
    support::capture_graph_settled(&mut renderer, &second, WIDTH, HEIGHT);
    let landed = renderer.wait_for_background_pipelines(LANDING);
    drop(renderer);
    assert!(landed, "the pipelines never landed");
    shader_stages_folded() - before
}

#[test]
fn a_stage_in_the_fold_is_folded_once_when_idle_memory_goes_meanwhile() {
    let _lock = support::gpu_test_lock();
    let undisturbed = stages_folded(|_| {});
    let released = stages_folded(|renderer| renderer.release_idle_memory(false));
    assert!(undisturbed > 0, "the card folds stages");
    assert_eq!(released, undisturbed, "a stage was folded again");
}

// Six cards on a renderer that has every pipeline of them but those of their
// own shaders, and their exact picture.
struct SixMissingShaders {
    renderer: support::LockedRenderer,
    scene: LayerNode,
    expected: Vec<u8>,
}

impl SixMissingShaders {
    // Without a driver cache several threads compile the shaders of a scene.
    fn on(device: &support::device::HeadlessDevice) -> Self {
        let scene = six_shader_scene(10);
        let expected = {
            let mut reference = support::LockedRenderer::on_device(device);
            support::capture_graph_settled(&mut reference, &scene, SCENE.0, SCENE.1).pixels
        };
        let mut renderer = support::LockedRenderer::on_device_compiling_in_background(device);
        // Other shaders bring what the two scenes share.
        support::capture_graph_settled(&mut renderer, &six_shader_scene(20), SCENE.0, SCENE.1);
        assert!(
            renderer.wait_for_background_pipelines(LANDING),
            "the pipelines never landed"
        );
        Self {
            renderer,
            scene,
            expected,
        }
    }

    fn frame(&mut self) -> Vec<u8> {
        support::capture_graph(&mut self.renderer, &self.scene, SCENE.0, SCENE.1).pixels
    }

    fn assert_settles_exactly(mut self) {
        let settled =
            support::capture_graph_settled(&mut self.renderer, &self.scene, SCENE.0, SCENE.1);
        drop(self.renderer);
        support::assert_same_bytes(
            "the settled scene",
            SCENE.0,
            &settled.pixels,
            &self.expected,
        );
    }
}

// One compile that takes long holds back the exact picture of the whole
// scene, and no frame shows a part of it.
#[test]
fn a_first_frame_keeps_its_picture_while_one_compiler_thread_is_held() {
    let _lock = support::gpu_test_lock();
    let device = device_without_driver_cache("held-compiler-thread");
    let mut cards = SixMissingShaders::on(&device);
    let hold = CompileHoldGuard::install_at(CompileHoldPoint::Build, 1);
    let (in_frame, off_frame) = (pipelines_created(), pipelines_created_off_frame());
    let first = cards.frame();
    wait_until("the other threads do not finish", || {
        support::assert_same_bytes("a held frame", SCENE.0, &cards.frame(), &first);
        hold.held_builds() == 1 && background_compiles_in_flight() == 1
    });
    assert!(
        pipelines_created_off_frame() > off_frame,
        "the other threads built nothing"
    );
    assert_eq!(pipelines_created(), in_frame, "a frame built a pipeline");
    drop(hold);
    cards.assert_settles_exactly();
}

// The shader of the first card lands while the frame that missed it is still
// drawn, and the frame draws the card. The other shaders take long, and no
// frame before they land takes the card away.
#[test]
fn a_card_whose_shader_lands_inside_a_frame_stays() {
    let _lock = support::gpu_test_lock();
    let device = device_without_driver_cache("landing-inside-a-frame");
    let mut cards = SixMissingShaders::on(&device);
    let first_build = CompileHoldGuard::install();
    let left_out = CompileHoldGuard::install_at(CompileHoldPoint::LeftOut, 1);
    let (first, others) = std::thread::scope(|scope| {
        let landing = scope.spawn(move || {
            wait_until("the frame leaves nothing out", || {
                left_out.held_builds() == 1
            });
            drop(first_build);
            wait_until("the first card's shader does not land", || {
                background_compiles_in_flight() == 0
            });
            let others = CompileHoldGuard::install();
            drop(left_out);
            others
        });
        let first = cards.frame();
        (first, landing.join().expect("the first shader lands"))
    });
    assert!(
        background_compiles_in_flight() > 0,
        "the other shaders do not compile"
    );
    support::assert_same_bytes("the second frame", SCENE.0, &cards.frame(), &first);
    drop(others);
    cards.assert_settles_exactly();
}
