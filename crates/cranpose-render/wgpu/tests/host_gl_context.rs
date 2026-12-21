// A host that makes a GL context and keeps it current on its own thread, as an OpenXR app does
// with its session's context, hands the renderer a device whose context wgpu does not own.
#![expect(unsafe_code, reason = "makes an EGL context and hands it to wgpu")]

use std::{
    ffi::c_void,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use cranpose_render_common::graph::{
    DrawRunNode, LayerNode, PrimitivePhase, ProjectiveTransform, RenderNode,
};
use cranpose_render_wgpu::pipelines_created;
use cranpose_ui_graphics::{
    Brush, Color, CompositingStrategy, DrawPrimitive, GraphicsLayer, LayerShape, Rect,
    RoundedCornerShape,
};
use khronos_egl as egl;

use crate::{
    first_screen_pipelines::{
        HEIGHT as CLIP_HEIGHT, WIDTH as CLIP_WIDTH, clip_tier_shapes, rounded_clip_card_screen,
    },
    support::{self, LockedRenderer},
};

const SIZE: u32 = 64;
// Mesa's display without a window system, which a test box without a display server has
const PLATFORM_SURFACELESS_MESA: egl::Enum = 0x31DD;

// An EGL context of the test's own, current on the test's thread.
struct HostContext {
    egl: egl::DynamicInstance<egl::EGL1_5>,
}

impl HostContext {
    fn make_current() -> Result<Self, String> {
        let egl = unsafe { egl::DynamicInstance::<egl::EGL1_5>::load_required() }
            .map_err(|error| format!("libEGL: {error}"))?;
        let display = unsafe {
            egl.get_platform_display(
                PLATFORM_SURFACELESS_MESA,
                egl::DEFAULT_DISPLAY,
                &[egl::ATTRIB_NONE],
            )
        }
        .map_err(|error| format!("EGL display: {error}"))?;
        egl.initialize(display)
            .map_err(|error| format!("EGL: {error}"))?;
        egl.bind_api(egl::OPENGL_ES_API)
            .map_err(|error| format!("EGL: {error}"))?;
        let config = egl
            .choose_first_config(
                display,
                &[
                    egl::RENDERABLE_TYPE,
                    egl::OPENGL_ES3_BIT,
                    egl::SURFACE_TYPE,
                    egl::PBUFFER_BIT,
                    egl::NONE,
                ],
            )
            .map_err(|error| format!("EGL: {error}"))?
            .ok_or("no GLES 3 config")?;
        let context = egl
            .create_context(
                display,
                config,
                None,
                &[egl::CONTEXT_CLIENT_VERSION, 3, egl::NONE],
            )
            .map_err(|error| format!("EGL context: {error}"))?;
        let surface = egl
            .create_pbuffer_surface(
                display,
                config,
                &[egl::WIDTH, 16, egl::HEIGHT, 16, egl::NONE],
            )
            .map_err(|error| format!("EGL surface: {error}"))?;
        egl.make_current(display, Some(surface), Some(surface), Some(context))
            .map_err(|error| format!("EGL: {error}"))?;
        Ok(Self { egl })
    }

    fn adapter(&self) -> Result<wgpu::Adapter, String> {
        let lookup = |name: &str| {
            self.egl
                .get_proc_address(name)
                .map_or(std::ptr::null(), |function| function as *const c_void)
        };
        let exposed = unsafe {
            wgpu::hal::gles::Adapter::new_external(lookup, wgpu::GlBackendOptions::default())
        }
        .ok_or("no GL adapter on the host's context")?;
        let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
        descriptor.backends = wgpu::Backends::GL;
        Ok(unsafe { wgpu::Instance::new(descriptor).create_adapter_from_hal(exposed) })
    }
}

#[test]
fn a_host_gl_context_draws_its_first_frame_whole() {
    let host = match HostContext::make_current() {
        Ok(host) => host,
        Err(error) => panic!("this test needs EGL with GLES 3: {error}"),
    };
    // A compiler thread that calls GL with no context current fails and ends
    let compiler_failures = Arc::new(AtomicUsize::new(0));
    let failures = Arc::clone(&compiler_failures);
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if std::thread::current()
            .name()
            .is_some_and(|name| name.starts_with("cranpose-"))
        {
            failures.fetch_add(1, Ordering::Relaxed);
        }
        previous(info);
    }));
    let adapter = host.adapter().expect("GL adapter");
    let mut renderer = LockedRenderer::on_adapter(&adapter).expect("renderer");
    let bounds = Rect {
        x: 0.0,
        y: 0.0,
        width: SIZE as f32,
        height: SIZE as f32,
    };
    let graph = support::page_graph(
        SIZE,
        SIZE,
        vec![RenderNode::DrawRun(DrawRunNode::new(
            PrimitivePhase::BeforeChildren,
            vec![DrawPrimitive::Rect {
                rect: bounds,
                brush: Brush::solid(Color::from_rgba_u8(220, 30, 40, 255)),
                stroke: None,
            }],
        ))],
    );
    // The background compiler's threads have no current context: a frame that waited for them
    // would show stand-ins.
    let frame = support::capture_graph(&mut renderer, &graph, SIZE, SIZE);
    let stats = renderer.last_frame_stats().expect("frame statistics");
    assert!(stats.pipelines_settled(), "{stats:?}");
    let middle = ((SIZE / 2 * SIZE + SIZE / 2) * 4) as usize;
    let pixel = &frame.pixels[middle..middle + 4];
    assert!(pixel[0] > 200 && pixel[1] < 60, "{pixel:?}");
    support::wait_for_background_compiler_idle();
    assert_eq!(compiler_failures.load(Ordering::Relaxed), 0);
}

const FIRST_SCREEN_ENDED: Duration = Duration::from_millis(2100);

fn gl_card_screen(fractional_clip: bool) -> LayerNode {
    // Fractional clip forces per-fragment SegmentClip::Tested; None exercises SegmentClip::Untested.
    let clip = fractional_clip.then_some(Rect {
        x: 0.25,
        y: 0.25,
        width: 63.5,
        height: 49.5,
    });
    let masked_card = crate::shared_test_support::layer_node(
        Rect {
            x: 0.0,
            y: 0.0,
            width: 64.0,
            height: 50.0,
        },
        ProjectiveTransform::translation(8.0, 6.0),
        GraphicsLayer {
            clip: true,
            shape: LayerShape::Rounded(RoundedCornerShape::uniform(10.0)),
            compositing_strategy: CompositingStrategy::Offscreen,
            ..GraphicsLayer::default()
        },
        clip_tier_shapes(clip),
    );
    support::page_graph(
        CLIP_WIDTH,
        CLIP_HEIGHT,
        vec![
            support::solid_rect(
                Rect {
                    x: 0.0,
                    y: 0.0,
                    width: CLIP_WIDTH as f32,
                    height: CLIP_HEIGHT as f32,
                },
                Color::BLACK,
            ),
            RenderNode::Layer(Box::new(masked_card)),
        ],
    )
}

#[test]
fn gl_clip_superset_and_unified_blit_reuse_recorded_programs_with_identical_pixels() {
    let host = match HostContext::make_current() {
        Ok(host) => host,
        Err(error) => panic!("this test needs EGL with GLES 3: {error}"),
    };
    let adapter = host.adapter().expect("GL adapter");
    assert_eq!(adapter.get_info().backend, wgpu::Backend::Gl);

    let mut recorder = LockedRenderer::on_adapter(&adapter).expect("GL recorder renderer");
    support::capture_graph(
        &mut recorder,
        &rounded_clip_card_screen(),
        CLIP_WIDTH,
        CLIP_HEIGHT,
    );
    #[expect(
        clippy::disallowed_methods,
        reason = "test waits out real FIRST_SCREEN_ENDED window"
    )]
    std::thread::sleep(FIRST_SCREEN_ENDED);
    let rounded_records = recorder
        .first_screen_pipelines()
        .expect("GL rounded first screen recorded");
    drop(recorder);

    for fractional_clip in [true, false] {
        let target = gl_card_screen(fractional_clip);
        let mut cold = LockedRenderer::on_adapter(&adapter).expect("cold GL renderer");
        let expected = support::capture_graph(&mut cold, &target, CLIP_WIDTH, CLIP_HEIGHT);
        drop(cold);

        let mut warmed = LockedRenderer::on_adapter(&adapter).expect("warmed GL renderer");
        warmed.build_first_screen_pipelines(&rounded_records, (CLIP_WIDTH, CLIP_HEIGHT));
        support::capture_graph(
            &mut warmed,
            &support::page_graph(CLIP_WIDTH, CLIP_HEIGHT, Vec::new()),
            CLIP_WIDTH,
            CLIP_HEIGHT,
        );
        let before = pipelines_created();
        let drawn = support::capture_graph(&mut warmed, &target, CLIP_WIDTH, CLIP_HEIGHT);
        let built = pipelines_created() - before;
        drop(warmed);

        assert_eq!(
            built, 0,
            "GL renderer pre-warmed with Rounded + unmasked blit must build 0 pipelines for fractional_clip={fractional_clip}"
        );
        let mut diffs = 0usize;
        let mut worst = 0u8;
        let mut first_diff = None;
        for (i, (a, b)) in drawn
            .pixels
            .as_chunks::<4>()
            .0
            .iter()
            .zip(expected.pixels.as_chunks::<4>().0.iter())
            .enumerate()
        {
            if a != b {
                diffs += 1;
                for c in 0..4 {
                    worst = worst.max(a[c].abs_diff(b[c]));
                }
                if first_diff.is_none() {
                    first_diff = Some((i % CLIP_WIDTH as usize, i / CLIP_WIDTH as usize, a, b));
                }
            }
        }
        assert_eq!(
            diffs, 0,
            "GL pixel diff fractional_clip={fractional_clip}: diffs={diffs}, worst={worst}, first={first_diff:?}"
        );
    }
}
