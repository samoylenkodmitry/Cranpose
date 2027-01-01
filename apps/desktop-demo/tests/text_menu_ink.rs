// The text menu over the content of an app. Its glass is clear, so its labels
// take light or dark from what lies behind them, whatever the theme says.

use std::time::Duration;

use cranpose_app_shell::AppShell;
use cranpose_core::CompositionLocalProvider;
use cranpose_render_wgpu::{CapturedFrame, WgpuRenderer};
use cranpose_ui::{
    local_on_light_surface,
    widgets::{
        text_selection_menu::{LiquidTextMenu, MenuAnchor, TextMenuItem, MENU_HEIGHT},
        Box, BoxSpec,
    },
    Color, Modifier, Size,
};

use crate::liquid_page_support::headless_renderer;

const WINDOW: (u32, u32) = (320, 160);
const PIXELS: (u32, u32) = (640, 320);
const DENSITY: f32 = 2.0;
const ANCHOR: MenuAnchor = MenuAnchor {
    center_x: 160.0,
    line_top: 110.0,
    line_bottom: 130.0,
};

fn menu_over(content: Color, light_theme: bool) -> Option<CapturedFrame> {
    let renderer = headless_renderer("text-menu-ink")?;
    let size = (WINDOW.0 as f32, WINDOW.1 as f32);
    let mut shell: AppShell<WgpuRenderer> = AppShell::new_with_size_and_density(
        renderer,
        cranpose_core::location_key(file!(), line!(), column!()),
        move || {
            CompositionLocalProvider(
                [local_on_light_surface().provides(light_theme)],
                move || {
                    Box(
                        Modifier::empty()
                            .size(Size::new(size.0, size.1))
                            .background(content),
                        BoxSpec::default(),
                        || {
                            let items =
                                ["Copy", "Quote"].map(|label| TextMenuItem::new(label, || {}));
                            LiquidTextMenu(ANCHOR, true, items.to_vec());
                        },
                    );
                },
            );
        },
        PIXELS,
        size,
        DENSITY,
    );
    for _ in 0..60 {
        shell.update_after_exact_interval(Duration::from_millis(16));
    }
    let frame = shell
        .renderer()
        .capture_frame_with_scale(PIXELS.0, PIXELS.1, DENSITY)
        .expect("the menu page draws");
    Some(frame)
}

// The luma of the label pixel that differs most from the middle of the menu
// between two labels.
fn ink(frame: &CapturedFrame) -> f32 {
    let luma = |x: usize, y: usize| {
        let at = (y * frame.width as usize + x) * 4;
        let [r, g, b] = [0, 1, 2].map(|channel| f32::from(frame.pixels[at + channel]));
        0.2126 * r + 0.7152 * g + 0.0722 * b
    };
    let middle = (ANCHOR.menu_top() + MENU_HEIGHT * 0.5) * DENSITY;
    let rows = (0..PIXELS.1 as usize).filter(|y| (*y as f32 - middle).abs() < 12.0);
    let columns = 180..300;
    let gap = (0..PIXELS.1 as usize).find(|y| *y as f32 > middle - 15.0);
    let ground = luma(200, gap.expect("the menu lies in the window"));
    rows.flat_map(|y| columns.clone().map(move |x| (x, y)))
        .map(|(x, y)| luma(x, y))
        .max_by(|a, b| (a - ground).abs().total_cmp(&(b - ground).abs()))
        .expect("the menu has pixels")
}

#[test]
fn the_labels_take_their_ink_from_the_content_behind_the_menu() {
    let light = Color(0.97, 0.97, 0.98, 1.0);
    let dark = Color(0.08, 0.09, 0.12, 1.0);
    for light_theme in [true, false] {
        let (Some(over_light), Some(over_dark)) =
            (menu_over(light, light_theme), menu_over(dark, light_theme))
        else {
            return;
        };
        let (on_light, on_dark) = (ink(&over_light), ink(&over_dark));
        assert!(
            on_light < 80.0,
            "dark ink over light content, light theme {light_theme}: {on_light}"
        );
        assert!(
            on_dark > 180.0,
            "light ink over dark content, light theme {light_theme}: {on_dark}"
        );
    }
}
