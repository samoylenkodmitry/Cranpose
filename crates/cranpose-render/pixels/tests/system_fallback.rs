//! Lazy system fallback fonts load on demand when layout encounters characters
//! missing from the app's own fonts, and apply within the same frame without
//! changing the layout of covered text.

use std::{cell::RefCell, rc::Rc};

use cranpose_app_shell::AppShell;
use cranpose_core::{MutableState, location_key, rememberMutableStateOf};
use cranpose_macros::composable;
use cranpose_render_common::{installed_fonts::installed_font_generation, text_fonts::TextFonts};
use cranpose_render_pixels::PixelsRenderer;
use cranpose_ui::{Column, ColumnSpec, Modifier, Text, TextStyle};
use cranpose_ui_graphics::Size;

type Captured = Rc<RefCell<Vec<MutableState<Size>>>>;

#[composable]
fn Lines(lines: &'static [&'static str], captured: Captured) {
    Column(Modifier::empty(), ColumnSpec::default(), move || {
        captured.borrow_mut().clear();
        for &line in lines {
            let size = rememberMutableStateOf(|| Size::ZERO);
            captured.borrow_mut().push(size);
            Text(
                line,
                Modifier::empty().report_size_state(size),
                TextStyle::default(),
            );
        }
    });
}

fn shell_for(
    fonts: TextFonts,
    lines: &'static [&'static str],
) -> (AppShell<PixelsRenderer>, impl Fn() -> Vec<Size>) {
    let captured: Captured = Rc::default();
    let content = Rc::clone(&captured);
    let shell = AppShell::new_with_size(
        PixelsRenderer::with_text_fonts(fonts),
        location_key(file!(), line!(), column!()),
        move || Lines(lines, Rc::clone(&content)),
        (320, 240),
        (320.0, 240.0),
    );
    let sizes = move || captured.borrow().iter().map(MutableState::value).collect();
    (shell, sizes)
}

#[test]
fn system_fallback_loads_lazily_and_resolves_missing_scripts_on_first_frame() {
    let before_generation = installed_font_generation();

    // Latin text covered by the default font must not trigger any OS fallback probe.
    let (mut latin, latin_sizes) = shell_for(
        TextFonts::from_fonts_or_default(&[]).with_system_fallback(),
        &["Hello world"],
    );
    latin.update();
    assert_eq!(
        installed_font_generation(),
        before_generation,
        "covered text must not load any system fallback fonts"
    );
    let latin_before = latin_sizes();

    // Baseline without system fallback (measures missing glyphs as .notdef tofu).
    const MISSING_LINES: &[&str] = &["𝐀𝐁𝐂𝐃", "مرحبا", "ქართული", "Hello world"];
    let (mut plain, plain_sizes) = shell_for(TextFonts::from_fonts_or_default(&[]), MISSING_LINES);
    plain.update();
    let tofu_sizes = plain_sizes();

    // With system fallback enabled: loads platform fonts on demand during frame 1.
    let (mut fallback, fallback_sizes) = shell_for(
        TextFonts::from_fonts_or_default(&[]).with_system_fallback(),
        MISSING_LINES,
    );
    fallback.update();
    let resolved_sizes = fallback_sizes();

    // Covered Latin text must keep its exact measurement.
    assert_eq!(resolved_sizes[3], latin_before[0]);

    // On desktop hosts with system fonts (macOS/Linux/Windows), at least one
    // missing script must load a fallback face and change measured dimensions.
    if installed_font_generation() > before_generation {
        assert!(
            resolved_sizes[0] != tofu_sizes[0]
                || resolved_sizes[1] != tofu_sizes[1]
                || resolved_sizes[2] != tofu_sizes[2],
            "installed fallback faces must lay out missing scripts on frame 1: tofu={tofu_sizes:?}, resolved={resolved_sizes:?}"
        );
    }

    // Apple Symbols, the first of the symbol fonts on macOS, has the arrow and
    // lacks the sign of the Saudi riyal, which the last font of the list has.
    #[cfg(target_os = "macos")]
    {
        let sizes_of = |fonts: TextFonts, lines| {
            let (mut shell, sizes) = shell_for(fonts, lines);
            shell.update();
            sizes()
        };
        let system = || TextFonts::from_fonts_or_default(&[]).with_system_fallback();
        const RIYAL: &[&str] = &["\u{20C1}"];
        // Every shell takes the installed fonts, so the box is measured first.
        let tofu = sizes_of(TextFonts::from_fonts_or_default(&[]), RIYAL);
        sizes_of(system(), &["\u{21F1}"]);
        assert_ne!(
            sizes_of(system(), RIYAL),
            tofu,
            "the search goes on after a font that lacks the character"
        );
    }
}
