// A window's frame never waits for the output conversion to compile. The frame
// that needs it first is copied into the presentable image where a copy gives
// the same bytes. Any other window shows its background until the conversion
// lands, and the frame after that draws the whole window. An image that a
// caller hands in holds its first frame when the draw returns.

use std::time::Duration;

use cranpose_render_common::{
    Renderer,
    graph::{LayerNode, ProjectiveTransform, RenderNode},
};
use cranpose_render_wgpu::{CompileHoldGuard, WgpuRenderer, pipelines_created};
use cranpose_ui_graphics::{Color, GraphicsLayer, Rect, RenderEffect};

use crate::{shared_test_support, support};

const SIZE: u32 = 48;
// An image that only a render pass writes: a GL window's.
const DRAWN: wgpu::TextureUsages =
    wgpu::TextureUsages::RENDER_ATTACHMENT.union(wgpu::TextureUsages::COPY_SRC);
// An image that also takes copies and no sampling: a D3D12 window's or a
// WebGL canvas's.
const COPIED: wgpu::TextureUsages = DRAWN.union(wgpu::TextureUsages::COPY_DST);
// An image that a frame draws straight into.
const SAMPLED: wgpu::TextureUsages = COPIED.union(wgpu::TextureUsages::TEXTURE_BINDING);

fn rect(x: f32, y: f32, width: f32, height: f32) -> Rect {
    Rect {
        x,
        y,
        width,
        height,
    }
}

// Two shapes on the page, under a blurred backdrop when `frosted`, whose
// frame then reads its own page.
fn page(frosted: bool) -> LayerNode {
    let mut nodes = vec![
        support::solid_rect(rect(4.0, 4.0, 24.0, 24.0), Color(0.9, 0.3, 0.1, 1.0)),
        support::solid_rect(rect(20.0, 20.0, 24.0, 24.0), Color(0.1, 0.5, 0.9, 1.0)),
    ];
    if frosted {
        nodes.push(RenderNode::Layer(Box::new(
            shared_test_support::layer_node(
                rect(0.0, 0.0, 30.0, 30.0),
                ProjectiveTransform::translation(9.0, 9.0),
                GraphicsLayer {
                    backdrop_effect: Some(RenderEffect::blur(4.0)),
                    ..GraphicsLayer::default()
                },
                Vec::new(),
            ),
        )));
    }
    support::page_graph(SIZE, SIZE, nodes)
}

struct Image {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
}

impl Image {
    fn new(
        renderer: &WgpuRenderer,
        format: wgpu::TextureFormat,
        usage: wgpu::TextureUsages,
    ) -> Self {
        let device = renderer.try_device().expect("device");
        let (texture, view) = support::render_target(device, SIZE, SIZE, format, usage);
        Self { texture, view }
    }

    fn draw(&self, renderer: &mut WgpuRenderer) {
        support::render_drawn(renderer, &self.texture, &self.view).expect("the frame is presented");
    }

    // Draws the image as a window's that comes cleared for each frame.
    fn draw_in_window(&self, renderer: &mut WgpuRenderer) {
        support::draw_settled(renderer, |renderer| {
            renderer.render_surface_image_for_tests(&self.texture, &self.view, None)
        })
        .expect("the frame is presented");
    }

    // Draws frames until none waits for a pipeline, then reads the image.
    fn settle(&self, renderer: &mut WgpuRenderer) -> Vec<u8> {
        for _ in 0..64 {
            self.draw(renderer);
            assert!(
                renderer.wait_for_background_pipelines(Duration::from_secs(30)),
                "the pipelines never landed"
            );
            if !renderer.needs_frame_warmup() && !renderer.awaits_pipelines() {
                return self.pixels(renderer);
            }
        }
        panic!("the frame never settled: {:?}", renderer.last_frame_stats());
    }

    fn pixels(&self, renderer: &WgpuRenderer) -> Vec<u8> {
        let queue = renderer.try_queue_for_tests().expect("queue");
        support::read_texture(renderer.try_device().expect("device"), queue, &self.texture)
    }
}

// A renderer that compiles in the background and has every pipeline of
// `page` but the output conversion, and the settled picture of that page.
fn settled_beside_conversion(
    page: &LayerNode,
    format: wgpu::TextureFormat,
) -> (WgpuRenderer, Vec<u8>) {
    let mut renderer = support::headless_renderer_compiling_in_background_for_beside_locked(format)
        .expect("GPU required");
    renderer.scene_mut().describe(page);
    let direct = Image::new(&renderer, format, SAMPLED);
    let settled = direct.settle(&mut renderer);
    (renderer, settled)
}

fn differs_from_first_pixel(pixels: &[u8], format: wgpu::TextureFormat) -> bool {
    let texel = format.block_copy_size(None).expect("a colour format") as usize;
    pixels
        .chunks_exact(texel)
        .any(|other| *other != pixels[..texel])
}

#[test]
fn a_window_without_copies_shows_the_background_until_the_conversion_lands() {
    let _lock = support::gpu_test_lock();
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let page = page(false);
    let (mut renderer, settled) = settled_beside_conversion(&page, format);
    let image = Image::new(&renderer, format, DRAWN);

    let hold = CompileHoldGuard::install();
    let before = pipelines_created();
    image.draw_in_window(&mut renderer);
    assert_eq!(pipelines_created(), before, "the frame compiled a pipeline");
    assert!(
        !differs_from_first_pixel(&image.pixels(&renderer), format),
        "the image shows the window's background"
    );
    assert!(renderer.awaits_pipelines(), "the frame is not final");
    drop(hold);

    assert!(renderer.wait_for_background_pipelines(Duration::from_secs(30)));
    assert!(
        renderer.needs_frame_warmup(),
        "the landing asks for a frame"
    );
    image.draw_in_window(&mut renderer);
    support::assert_same_bytes(
        "the frame after the conversion lands",
        SIZE,
        &image.pixels(&renderer),
        &settled,
    );
    assert_eq!(
        pipelines_created(),
        before,
        "a later frame compiled a pipeline"
    );
}

#[test]
fn a_callers_image_without_copies_holds_its_first_frame() {
    let _lock = support::gpu_test_lock();
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let (mut renderer, settled) = settled_beside_conversion(&page(false), format);
    let image = Image::new(&renderer, format, DRAWN);

    let _hold = CompileHoldGuard::install();
    image.draw(&mut renderer);
    support::assert_same_bytes("the first frame", SIZE, &image.pixels(&renderer), &settled);
    assert!(!renderer.awaits_pipelines(), "the first frame is final");
}

#[test]
fn an_image_that_takes_copies_shows_the_frame_while_the_conversion_compiles() {
    let _lock = support::gpu_test_lock();
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let page = page(true);
    let (mut renderer, settled) = settled_beside_conversion(&page, format);
    let image = Image::new(&renderer, format, COPIED);

    let hold = CompileHoldGuard::install();
    let before = pipelines_created();
    image.draw(&mut renderer);
    assert_eq!(pipelines_created(), before, "the frame compiled a pipeline");
    support::assert_same_bytes("the copied frame", SIZE, &image.pixels(&renderer), &settled);
    assert!(!renderer.awaits_pipelines(), "the copied frame is final");
    drop(hold);

    assert!(renderer.wait_for_background_pipelines(Duration::from_secs(30)));
    renderer.scene_mut().describe(&page);
    image.draw(&mut renderer);
    support::assert_same_bytes(
        "the converted frame",
        SIZE,
        &image.pixels(&renderer),
        &settled,
    );
    assert_eq!(
        pipelines_created(),
        before,
        "a later frame compiled a pipeline"
    );
}

// A target of a format that no frame composes in converts its every frame, so
// its renderer builds the conversion before the first one.
#[test]
fn a_target_that_always_converts_builds_the_conversion_before_its_first_frame() {
    let _lock = support::gpu_test_lock();
    for format in [
        wgpu::TextureFormat::Rgba16Float,
        wgpu::TextureFormat::Rgba8UnormSrgb,
    ] {
        let mut renderer =
            support::headless_renderer_compiling_in_background_for_beside_locked(format)
                .expect("GPU required");
        assert!(renderer.wait_for_background_pipelines(Duration::from_secs(30)));
        let image = Image::new(&renderer, format, SAMPLED);
        renderer.scene_mut().describe(&page(false));

        let _hold = CompileHoldGuard::install();
        let before = pipelines_created();
        image.draw(&mut renderer);
        assert_eq!(
            pipelines_created(),
            before,
            "the {format:?} frame compiled a pipeline"
        );
        assert!(
            differs_from_first_pixel(&image.pixels(&renderer), format),
            "the first {format:?} frame shows the page"
        );
    }
}
