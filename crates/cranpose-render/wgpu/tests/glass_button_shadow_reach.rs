use std::sync::atomic::{AtomicBool, Ordering};

use cranpose_liquid::{
    Glass, GlassButton, GlassButtonSpec, GlassShadow, LiquidModifierExt, LiquidShape, LiquidTheme,
    LiquidThemeSpec,
};
use cranpose_render_wgpu::CapturedFrame;
use support::page::*;

use crate::support;

const FRAME_WIDTH: u32 = 320;
const FRAME_HEIGHT: u32 = 200;
const BUTTON: [f32; 4] = [80.0, 60.0, 160.0, 52.0];

static SHADOW: AtomicBool = AtomicBool::new(true);

/// A glass button whose glass is not clipped to its shape: the glass shader
/// draws the button's drop shadow itself, around the button and past its box.
#[composable]
fn GlassButtonPage() {
    LiquidTheme(LiquidThemeSpec::default(), || {
        FramePage(
            FRAME_WIDTH,
            FRAME_HEIGHT,
            Color(0.96, 0.93, 0.9, 1.0),
            || {
                let glass = Glass::regular()
                    .no_clip()
                    .shadow(SHADOW.load(Ordering::Relaxed));
                GlassButton(
                    rect_modifier(BUTTON),
                    GlassButtonSpec::glass().with_glass(glass),
                    || {},
                    || {},
                );
            },
        );
    });
}

fn capture(shadow: bool) -> Option<Vec<u8>> {
    SHADOW.store(shadow, Ordering::Relaxed);
    support::warm_app_frame(GlassButtonPage, FRAME_WIDTH, FRAME_HEIGHT)
        .map(|(frame, _)| frame.pixels)
}

#[test]
fn a_glass_buttons_own_shadow_reaches_past_its_box() {
    let Some(with_shadow) = capture(true) else {
        return;
    };
    let without_shadow = capture(false).expect("headless WGPU init failed mid-suite");
    let (outside_differing, outside_max_delta) =
        support::difference_outside(FRAME_WIDTH, &with_shadow, &without_shadow, BUTTON);
    eprintln!(
        "shadow on vs off outside the button: {outside_differing} pixels differ, by at most \
         {outside_max_delta}"
    );
    assert!(
        outside_differing > 500 && outside_max_delta >= 4,
        "the glass's own drop shadow must darken the page around the button; \
         {outside_differing} pixels outside it differ by at most {outside_max_delta} levels, so \
         the composite cut the shadow at the button's rectangle"
    );
}

const CARD: [f32; 4] = [60.0, 40.0, 200.0, 80.0];
const CARD_BOTTOM: u32 = 120;

// A card whose glass draws a shadow of 24 points around it.
#[composable]
fn CardPage() {
    LiquidTheme(LiquidThemeSpec::default(), || {
        FramePage(FRAME_WIDTH, FRAME_HEIGHT, Color::WHITE, || {
            let glass = Glass::regular()
                .shape(LiquidShape::RoundedRect(20.0))
                .shadow_style(GlassShadow::new(Color::BLACK, 24.0, 0.0, 0.0))
                .no_clip();
            Box(
                rect_modifier(CARD).glass_effect(glass),
                BoxSpec::default(),
                || {},
            );
        });
    });
}

fn capture_card(density: u32) -> Option<CapturedFrame> {
    let (_lock, renderer) = support::headless_renderer_parts().ok()?;
    let key = cranpose_core::location_key(file!(), line!(), column!());
    let mut shell = cranpose_app_shell::AppShell::new(renderer, key, CardPage);
    let (width, height) = (FRAME_WIDTH * density, FRAME_HEIGHT * density);
    shell.set_density(density as f32);
    shell.set_viewport(FRAME_WIDTH as f32, FRAME_HEIGHT as f32);
    shell.set_buffer_size(width, height);
    shell.update();
    shell.update();
    Some(support::settle(|| {
        let (frame, stats) = support::warm_shell_frame(&mut shell, width, height);
        (stats, frame)
    }))
}

#[test]
fn the_shadow_of_a_card_is_as_wide_at_every_density() {
    let (Some(once), Some(thrice)) = (capture_card(1), capture_card(3)) else {
        return;
    };
    let red =
        |frame: &CapturedFrame, x: u32, y: u32| frame.pixels[((y * frame.width + x) * 4) as usize];
    for below in [2, 6, 10, 14, 18] {
        let y = CARD_BOTTOM + below;
        let one = red(&once, FRAME_WIDTH / 2, y);
        let three = red(&thrice, FRAME_WIDTH * 3 / 2 + 1, y * 3 + 1);
        assert!(one < 250, "the shadow reaches {below} points down: {one}");
        assert!(
            one.abs_diff(three) <= 4,
            "{below} points under the card: {one} at one pixel a point, {three} at three"
        );
    }
}
