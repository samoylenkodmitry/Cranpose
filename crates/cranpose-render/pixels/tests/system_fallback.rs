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

#[cfg(target_os = "linux")]
#[path = "../../../cranpose-text/tests/text_engine/collection.rs"]
mod collection;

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

// How large each of `lines` is with the default font alone, where the
// characters that it lacks are boxes, and then with the system's fonts.
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
fn sizes_without_and_with_the_system(lines: &'static [&'static str]) -> (Vec<Size>, Vec<Size>) {
    let sizes_of = |fonts: TextFonts| {
        let (mut shell, sizes) = shell_for(fonts, lines);
        shell.update();
        sizes()
    };
    // Every shell takes the installed fonts, so the boxes are measured first.
    let boxes = sizes_of(TextFonts::from_fonts_or_default(&[]));
    let drawn = sizes_of(TextFonts::from_fonts_or_default(&[]).with_system_fallback());
    (boxes, drawn)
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
}

// These systems have a font for each line. One font has few of them: the fonts
// of a collection take turns with single ones, and macOS needs a readable font
// for Chinese in place of PingFang, with which it draws the language itself.
#[cfg(any(target_os = "macos", target_os = "windows"))]
#[test]
fn the_system_has_a_font_for_each_script() {
    const LINES: &[&str] = &[
        "你",
        "这",
        "這",
        "ひらがな",
        "한국어",
        "বাংলা",
        "தமிழ்",
        "ਪੰਜਾਬੀ",
        "ગુજરાતી",
        "తెలుగు",
        "ಕನ್ನಡ",
        "മലയാളം",
        "සිංහල",
        "ລາວ",
        "ខ្មែរ",
        "မြန်မာ",
        "བོད་ཡིག",
        "አማርኛ",
        "ᏣᎳᎩ",
        "ᐃᓄᒃᑎᑐᑦ",
        "ꆈꌠꉙ",
        "ᠮᠣᠩᠭᠣᠯ",
        "𓀀𓀁𓀂",
        #[cfg(target_os = "macos")]
        "\u{20C1}\u{21F1}",
        "𐌰𐌱𐌲",
    ];
    let (boxes, drawn) = sizes_without_and_with_the_system(LINES);
    let missing: Vec<&str> = (0..LINES.len())
        .filter(|&line| boxes[line] == drawn[line])
        .map(|line| LINES[line])
        .collect();
    assert!(missing.is_empty(), "no font for {missing:?}");
}

// Runs the test `name` again in a process for which the system has only the
// font files `files`, and is true in that process. fontconfig reads its
// settings once in a process.
#[cfg(target_os = "linux")]
#[expect(
    clippy::disallowed_methods,
    reason = "the child process tells itself from its parent by the system's fonts"
)]
fn is_alone_with_fonts(name: &str, files: &[(&str, Vec<u8>)]) -> bool {
    const SETTINGS: &str = "FONTCONFIG_FILE";
    let folder = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let settings = folder.join("fonts.conf");
    if std::env::var_os(SETTINGS).is_some_and(|file| file == settings) {
        return true;
    }

    std::fs::create_dir_all(&folder).expect("a folder for the fonts");
    for (file, bytes) in files {
        std::fs::write(folder.join(file), bytes).expect("the font is written");
    }
    let path = folder.display();
    std::fs::write(
        &settings,
        format!("<fontconfig><dir>{path}</dir><cachedir>{path}/cache</cachedir></fontconfig>"),
    )
    .expect("the settings are written");
    let output = std::process::Command::new(std::env::current_exe().expect("test binary"))
        .args(["--exact", name, "--nocapture"])
        .env(SETTINGS, &settings)
        .output()
        .expect("the child runs");
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    false
}

// A system whose only file is a collection with a Latin font and a Han font.
#[cfg(target_os = "linux")]
#[test]
fn linux_finds_a_font_inside_a_collection() {
    let font = |name: &str| {
        let fonts = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../cranpose-text/tests/fonts/CranposeTest"
        );
        std::fs::read(format!("{fonts}{name}.ttf")).expect(name)
    };
    let both = collection::collection(vec![font("Kerns"), font("HanSC")]);
    if is_alone_with_fonts(
        "linux_finds_a_font_inside_a_collection",
        &[("two.ttc", both)],
    ) {
        // The last character is one that no font has.
        let (boxes, drawn) = sizes_without_and_with_the_system(&["直骨", "\u{0378}"]);
        assert_ne!(drawn[0], boxes[0], "the Han font draws its line");
        assert_eq!(drawn[1], boxes[1], "nothing else took the box's place");
    }
}

#[cfg(target_os = "linux")]
#[test]
fn linux_without_fonts_keeps_the_boxes() {
    if is_alone_with_fonts("linux_without_fonts_keeps_the_boxes", &[]) {
        let (boxes, drawn) = sizes_without_and_with_the_system(&["直骨"]);
        assert_eq!(drawn, boxes);
    }
}
