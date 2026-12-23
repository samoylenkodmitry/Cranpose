use std::cell::Cell;

use cranpose_app_shell::AppShell;
use cranpose_core::{MutableState, location_key, mutableStateOf, remember};
use cranpose_liquid::prelude::*;
use cranpose_macros::composable;
use cranpose_render_common::Renderer;
use cranpose_render_wgpu::WgpuRenderer;
use cranpose_ui::{
    Modifier,
    widgets::{Box, BoxSpec},
};
use cranpose_ui_graphics::Color;

use crate::support;

const WIDTH: u32 = 120;
const HEIGHT: u32 = 80;
const FRAME_NANOS: u64 = 16_666_667;

thread_local! {
    static CHECKED: Cell<Option<MutableState<bool>>> = const { Cell::new(None) };
}

#[composable]
fn Page() {
    let checked = remember(|| mutableStateOf(false)).with(|state| *state);
    CHECKED.set(Some(checked));
    LiquidTheme(LiquidThemeSpec::system(SchemeMode::Light), move || {
        Box(
            Modifier::empty()
                .fill_max_size()
                .background(Color::WHITE)
                .padding(20.0),
            BoxSpec::default(),
            move || LiquidToggle(Modifier::empty(), checked.get(), |_| {}),
        );
    });
}

// The off color lets the page through. A blend that ignores it turns the track
// up to 14 levels darker than both ends on the way.
#[test]
fn the_track_of_a_toggle_blends_evenly_between_its_ends() {
    let (_lock, mut renderer) = support::headless_renderer_parts().expect("toggle renderer");
    let context = cranpose_ui::AppContext::new();
    renderer.attach_app_context_services(&context);
    let mut shell = AppShell::new(renderer, location_key(file!(), line!(), column!()), Page);
    shell.set_viewport(WIDTH as f32, HEIGHT as f32);
    shell.set_buffer_size(WIDTH, HEIGHT);
    let mut now = 1_000_000_000;
    let mut pixel = |shell: &mut AppShell<WgpuRenderer>, x: usize| {
        now += FRAME_NANOS;
        shell.update_at_frame_time_nanos(now);
        let frame = shell.renderer().capture_frame(WIDTH, HEIGHT).expect("page");
        let at = (34 * WIDTH as usize + x) * 4;
        [0, 1, 2].map(|channel| f32::from(frame.pixels[at + channel]))
    };
    pixel(&mut shell, 23);
    // The thumb covers the other end of the track.
    let off = pixel(&mut shell, 80);
    CHECKED.get().expect("the page composed").set(true);
    // By then the thumb and its shadow have left the start of the track.
    let moving: Vec<_> = (0..60).map(|_| pixel(&mut shell, 23)).skip(12).collect();
    let on = *moving.last().expect("sixty frames");
    let blended = moving
        .iter()
        .filter(|color| color[0] > on[0] + 20.0 && color[0] < off[0] - 20.0)
        .inspect(|color| {
            let share = (off[0] - color[0]) / (off[0] - on[0]);
            for channel in [1, 2] {
                let even = off[channel] + (on[channel] - off[channel]) * share;
                assert!(
                    (color[channel] - even).abs() <= 4.0,
                    "{color:?} strays from the blend of {off:?} and {on:?}"
                );
            }
        })
        .count();
    assert!(blended >= 4, "the track recolors over several frames");
}
