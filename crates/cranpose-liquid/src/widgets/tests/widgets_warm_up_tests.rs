use cranpose_ui::{Color, Modifier, Size};
use cranpose_ui_graphics::{LIQUID_GLASS_WGSL, RuntimeShader, shader_warm_ups_after};

use super::{
    tab_flight_lens::{WARM_UP_STRAIN, touched_lens_shaders},
    tab_lighting, vibrancy,
};
use crate::prelude::*;

#[test]
fn composing_a_tab_bar_requests_the_shaders_its_touch_draws() {
    // The bar composes its lighting and cells where it measures them, so
    // the first frame, not composition alone, asks for their pipelines.
    let mut robot = cranpose_testing::create_headless_robot_test(400, 120, || {
        LiquidTheme(LiquidThemeSpec::default(), || {
            LiquidTabBar(
                Modifier::empty(),
                LiquidTabBarSpec::default(),
                0,
                |_| {},
                |tabs| {
                    tabs.tab(icons::STAR, "Discover");
                    tabs.tab(icons::BOOKMARK, "Saved");
                },
            );
        });
    });
    robot.wait_for_idle();

    let requested = shader_warm_ups_after(0);
    for warm_up in tab_lighting::shader_warm_ups()
        .into_iter()
        .chain(vibrancy::shader_warm_ups())
    {
        assert!(
            requested.contains(&warm_up),
            "a composed tab bar must ask for the pipelines its press and ink draw with"
        );
    }
    assert!(
        requested
            .iter()
            .any(|warm_up| warm_up.source() == LIQUID_GLASS_WGSL),
        "a composed tab bar must ask for its touched lens's glass"
    );
}

#[test]
fn a_glass_without_content_requests_the_mask_that_a_press_draws() {
    let mut robot = cranpose_testing::create_headless_robot_test(200, 120, || {
        LiquidTheme(LiquidThemeSpec::default(), || {
            let place = Modifier::empty().size(Size::new(180.0, 90.0));
            GlassSurface(place.clickable(|_| {}), Glass::regular(), || {});
        });
    });
    robot.wait_for_idle();

    let masks_content = |warm_up: &RuntimeShader| {
        let content_mask = 112;
        warm_up.source() == LIQUID_GLASS_WGSL
            && warm_up
                .uniforms()
                .get(content_mask)
                .is_some_and(|mask| *mask > 0.5)
    };
    assert!(
        shader_warm_ups_after(0).iter().any(masks_content),
        "the first press must find the program that masks the content"
    );
}

#[test]
fn a_lens_draws_the_programs_that_the_bar_asked_for_under_any_strain() {
    let app_context = cranpose_ui::AppContext::new();
    let _scope = app_context.enter_scope();
    let colors = LiquidColors::light(Color::BLUE);
    let programs = |strain| -> Vec<u64> {
        touched_lens_shaders(&colors, Some((400.0, 31.0)), strain)
            .iter()
            .map(RuntimeShader::overrides_hash)
            .collect()
    };
    let asked = programs(WARM_UP_STRAIN);
    for strain in [Size::ZERO, Size::new(-0.2, 0.05), Size::new(0.0, 0.3)] {
        assert!(
            programs(strain).iter().all(|drawn| asked.contains(drawn)),
            "a lens under {strain:?} draws a program that no tab bar asked for"
        );
    }
}
