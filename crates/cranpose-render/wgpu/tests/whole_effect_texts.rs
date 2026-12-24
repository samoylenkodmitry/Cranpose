// A build compiles no module of the whole text of a glass, of a tab bar's ink
// or of a control's content, because each of their draws sets the constants of
// its text. A page draws all three here, in a first start and in a start that
// knows the pipelines of the first one.

use std::time::{Duration, Instant};

use cranpose_app_shell::AppShell;
use cranpose_core::location_key;
use cranpose_liquid::prelude::*;
use cranpose_macros::composable;
use cranpose_render_wgpu::WgpuRenderer;
use cranpose_shader_precompile::{
    CapturedShaderVariant, PrecompileTarget, RuntimeShaderBundle, parse_captured_shader_records,
};
use cranpose_ui::{
    Modifier,
    widgets::{Box, BoxSpec},
};

use crate::{
    precompiled_shader_parity::parity_test_dir,
    support::{self, device::Pipelines, rect_modifier},
};

const WIDTH: u32 = 360;
const HEIGHT: u32 = 200;
const FRAME: Duration = Duration::from_nanos(16_666_667);
// The middle of the chosen cell of a control and of the cell beside it. The
// lens rises when a press takes it, and follows the drag.
const CHOSEN_X: f32 = 73.0;
const BESIDE_X: f32 = 180.0;
const SEGMENTS_Y: f32 = 36.0;
const TABS_Y: f32 = 140.0;

#[composable]
fn Controls() {
    LiquidTheme(LiquidThemeSpec::system(SchemeMode::Light), || {
        Box(
            rect_modifier([20.0, 20.0, 320.0, 32.0]),
            BoxSpec::default(),
            || {
                LiquidSegmentedControl(
                    Modifier::empty().width(320.0),
                    0,
                    |_| {},
                    |scope| {
                        scope.segment("All");
                        scope.segment("Unread");
                        scope.segment("Saved");
                    },
                );
            },
        );
        Box(
            rect_modifier([20.0, 100.0, 320.0, 80.0]),
            BoxSpec::default(),
            || {
                LiquidTabBar(
                    Modifier::empty().width(320.0),
                    LiquidTabBarSpec::default(),
                    0,
                    |_| {},
                    |scope| {
                        scope.tab(icons::FOLDER, "Files");
                        scope.tab(icons::SEARCH, "Search");
                        scope.tab(icons::SETTINGS, "Settings");
                    },
                );
            },
        );
    });
}

fn show(shell: &mut AppShell<WgpuRenderer>, frames: usize) {
    for _ in 0..frames {
        shell.update_after_exact_interval(FRAME);
        support::settle(|| {
            let renderer = shell.renderer();
            let frame = renderer.capture_frame(WIDTH, HEIGHT).expect("the controls");
            (
                renderer.last_frame_stats().expect("frame statistics"),
                frame,
            )
        });
    }
}

// The pipelines that a start drew with, in the form that a build reads.
fn pipelines_of_a_start(earlier: Option<&[u8]>) -> Vec<u8> {
    let mut renderer = support::compiling_renderer(Pipelines::Background).expect("a renderer");
    if let Some(earlier) = earlier {
        renderer.build_first_screen_pipelines(earlier, (WIDTH, HEIGHT));
    }
    let mut shell = AppShell::new_with_size_and_density(
        renderer,
        location_key(file!(), line!(), column!()),
        Controls,
        (WIDTH, HEIGHT),
        (WIDTH as f32, HEIGHT as f32),
        1.0,
    );
    show(&mut shell, 2);
    for y in [SEGMENTS_Y, TABS_Y] {
        shell.set_cursor_at_event_time(CHOSEN_X, y, shell.exact_pointer_event_time(None));
        assert!(
            shell.pointer_pressed_at_event_time(shell.exact_pointer_event_time(None)),
            "the press reaches the control"
        );
        show(&mut shell, 8);
        shell.set_cursor_at_event_time(BESIDE_X, y, shell.exact_pointer_event_time(None));
        show(&mut shell, 4);
        shell.pointer_released_at_event_time(shell.exact_pointer_event_time(None));
        show(&mut shell, 2);
    }
    let deadline = Instant::now() + Duration::from_secs(30);
    let renderer = shell.renderer();
    loop {
        if let Some(mut records) = renderer.first_screen_pipelines() {
            records.extend(renderer.visited_pipelines(&[]).unwrap_or_default());
            return records;
        }
        assert!(Instant::now() < deadline, "the first screen never ended");
        support::pause(Duration::from_millis(50));
    }
}

#[test]
fn no_control_draws_with_the_whole_text_of_its_effect() {
    let _lock = support::gpu_test_lock();
    if support::compiling_renderer(Pipelines::Inline).is_err() {
        eprintln!("skipping: no headless WGPU device");
        return;
    }
    let dir = parity_test_dir("whole_effect_texts");
    let mut bundle =
        RuntimeShaderBundle::new("framework").with_target(PrecompileTarget::VulkanSpirV);
    bundle.add_framework_runtime_shaders();
    let built = bundle
        .compile_in_memory_bundle(&dir)
        .expect("the effects of the framework compile")
        .variants;
    drop(std::fs::remove_dir_all(&dir));

    let first = pipelines_of_a_start(None);
    let second = pipelines_of_a_start(Some(&first));
    for (start, records) in [("first", first), ("second", second)] {
        let drawn = parse_captured_shader_records(&records).expect("the records of a start");
        let mut without_module = 0;
        for (name, source, overrides, effect) in &built {
            if effect.spirv.is_some() {
                continue;
            }
            without_module += 1;
            let of_text = |variant: &&CapturedShaderVariant| variant.source_hash == *source;
            let mut variants = drawn.iter().filter(of_text).peekable();
            assert!(
                variants.peek().is_some(),
                "the {start} start draws no effect with the text of `{name}`"
            );
            assert!(
                variants.all(|variant| variant.overrides_hash != *overrides),
                "the {start} start draws with `{name}`, which the build does not compile"
            );
        }
        assert_eq!(without_module, 3, "the texts whose draws all set constants");
    }
}
