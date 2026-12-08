use std::rc::Rc;

use cranpose_app_shell::{AppShell, DisplayScale};
use cranpose_render_wgpu::WgpuRenderer;
use cranpose_ui::{Box, BoxSpec, Modifier, Size};

use super::WindowMenuBar;
use crate::{
    WindowConfig, WindowModifierExt,
    desktop::menus::{Menu, MenuItem},
    native_window::{NativeWindowRegistry, with_native_window_registry},
};

const WINDOW: (u32, u32) = (200, 100);

// What the primary root holds outside the bar.
#[derive(Clone, Copy)]
enum Content {
    Nothing,
    OnlyAWindow,
    FillingTheWindow,
}

fn shell(menus: Vec<Menu>, content: Content) -> (AppShell<WgpuRenderer>, Rc<NativeWindowRegistry>) {
    let registry = Rc::new(NativeWindowRegistry::default());
    let mut shell = crate::window_shell::window_shell(
        WgpuRenderer::new(&[]),
        &registry,
        move || {
            WindowMenuBar(menus.clone(), move || match content {
                Content::Nothing => {}
                Content::OnlyAWindow => {
                    Box(
                        Modifier::empty().window(WindowConfig::new("Settings", 120.0, 80.0)),
                        BoxSpec::default(),
                        || {
                            Box(Modifier::empty().fill_max_size(), BoxSpec::default(), || {});
                        },
                    );
                }
                Content::FillingTheWindow => {
                    Box(Modifier::empty().fill_max_size(), BoxSpec::default(), || {});
                }
            });
        },
        WINDOW,
        (WINDOW.0 as f32, WINDOW.1 as f32),
        DisplayScale::linear(1.0, 1.0),
    );
    with_native_window_registry(&registry, || shell.update());
    (shell, registry)
}

fn a_menu() -> Vec<Menu> {
    vec![Menu::new("File").item(MenuItem::new("Quit", || {}))]
}

#[test]
fn a_bar_without_menus_around_nothing_leaves_the_primary_window_nothing_to_show() {
    let (mut shell, _registry) = shell(Vec::new(), Content::Nothing);
    assert!(!shell.primary_has_content());
}

#[test]
fn a_bar_without_menus_around_only_a_window_leaves_the_primary_window_nothing_to_show() {
    let (mut shell, _registry) = shell(Vec::new(), Content::OnlyAWindow);
    assert!(!shell.primary_has_content());
}

#[test]
fn a_bar_with_menus_shows_in_the_primary_window() {
    let (mut shell, _registry) = shell(a_menu(), Content::OnlyAWindow);
    assert!(shell.primary_has_content());
}

#[test]
fn the_content_under_a_bar_without_menus_still_fills_the_window() {
    let (mut shell, _registry) = shell(Vec::new(), Content::FillingTheWindow);
    assert!(shell.primary_has_content());
    assert_eq!(
        shell.primary_content_size(),
        Some(Size::new(WINDOW.0 as f32, WINDOW.1 as f32))
    );
}
