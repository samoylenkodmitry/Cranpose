//! Cranpose half of the Cranpose versus Jetpack Compose comparison.
//!
//! Every screen mirrors `compose-app` element for element; see `../README.md`.
#![deny(unsafe_code)]

mod data;
mod screens;
#[cfg(all(feature = "web", target_arch = "wasm32"))]
mod web;

#[cfg(all(feature = "web", target_arch = "wasm32"))]
#[global_allocator]
static HEAP: cranpose::web::Heap = cranpose::web::Heap::new();

use cranpose::prelude::*;
pub use screens::{
    gauntlet::{GauntletLoad, GauntletScreen},
    patchwork::{ChatSource, PatchworkLoad, PatchworkScreen},
    wall::{WallLoad, WallScreen},
    workspace::{FRAME_OBSERVER, WorkspaceFrame, WorkspaceMode},
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Scenario {
    Feed,
    Ticker,
    Particles,
    Layers,
    Blurs,
    BlurShader,
    BackdropHit,
    BackdropMiss,
    Shadows,
    Borders,
    Grid,
    GridLayer,
    Deep,
    DeepLayer,
    Charts,
    Counters,
    Article,
    Paragraph,
    Labels,
    AtlasLabels,
    Words,
    Flings,
    Workspace,
    Gauntlet,
    Wall,
    Patchwork,
}

impl Scenario {
    // Each scenario with the name that a launch gives and the title of its
    // screen.
    const ALL: [(Self, &'static str, &'static str); 26] = [
        (Self::Feed, "feed", "Cranpose · feed"),
        (Self::Ticker, "ticker", "Cranpose · ticker"),
        (Self::Particles, "particles", "Cranpose · particles"),
        (Self::Layers, "layers", "Cranpose · layers"),
        (Self::Blurs, "blurs", "Cranpose · blurs"),
        (Self::BlurShader, "blur_shader", "Cranpose · blur + shader"),
        (Self::BackdropHit, "backdrop_hit", "Cranpose · backdrop hit"),
        (
            Self::BackdropMiss,
            "backdrop_miss",
            "Cranpose · backdrop miss",
        ),
        (Self::Shadows, "shadows", "Cranpose · shadows"),
        (Self::Borders, "borders", "Cranpose · borders"),
        (Self::Grid, "grid", "Cranpose · grid"),
        (Self::GridLayer, "grid_layer", "Cranpose · grid + layers"),
        (Self::Deep, "deep", "Cranpose · deep"),
        (Self::DeepLayer, "deep_layer", "Cranpose · deep + layers"),
        (Self::Charts, "charts", "Cranpose · charts"),
        (Self::Counters, "counters", "Cranpose · counters"),
        (Self::Article, "article", "Cranpose · article"),
        (Self::Paragraph, "paragraph", "Cranpose · paragraph"),
        (Self::Labels, "labels", "Cranpose · labels"),
        (Self::AtlasLabels, "atlas-labels", "Cranpose · atlas labels"),
        (Self::Words, "sung-words", "Cranpose · sung words"),
        (Self::Flings, "flings", "Cranpose · flings"),
        (Self::Workspace, "workspace", "Cranpose · trading workspace"),
        // Both apps title it alike: the two pictures are compared.
        (Self::Gauntlet, "gauntlet", "Gauntlet"),
        (Self::Wall, "wall", "Still wall"),
        (Self::Patchwork, "patchwork", "Patchwork"),
    ];

    fn from_name(name: &str) -> Self {
        Self::ALL
            .iter()
            .find(|(_, known, _)| *known == name)
            .map_or(Self::Feed, |(scenario, ..)| *scenario)
    }

    fn title(self) -> &'static str {
        Self::ALL
            .iter()
            .find(|(scenario, ..)| *scenario == self)
            .map_or("Cranpose", |(.., title)| *title)
    }
}

/// The Roboto faces every app loads: on Android the device's own, the files
/// the Compose app loads, so both frameworks shape and measure identical
/// fonts; on a desktop the ones in the folder `PERF_FONTS` names, which
/// every desktop app loads. After them comes the monospaced face of the
/// chat's code, where the folder holds it. Read once and kept for the life
/// of the process.
#[cfg(any(
    target_os = "android",
    feature = "desktop",
    all(feature = "web", target_arch = "wasm32")
))]
fn roboto_faces() -> &'static [&'static [u8]] {
    let faces: Vec<&'static [u8]> = [
        "Roboto-Regular.ttf",
        "Roboto-Medium.ttf",
        "Roboto-Bold.ttf",
        "DejaVuSansMono.ttf",
    ]
    .iter()
    .filter_map(|file| match perf_data::font_bytes(file) {
        Ok(bytes) => Some(&*Box::leak(bytes.into_boxed_slice())),
        Err(error) => {
            log::warn!("font {file} unavailable: {error}");
            None
        }
    })
    .collect();
    Box::leak(faces.into_boxed_slice())
}

/// On Android the app draws in the device's Roboto, so the APK carries no
/// font of its own, as the Compose APK does not.
#[cfg(target_os = "android")]
pub fn create_app() -> AppLauncher<AppFonts> {
    launcher().with_fonts(roboto_faces())
}

/// Runs the app in a desktop window in the Roboto files every desktop app loads.
#[cfg(all(not(target_os = "android"), feature = "desktop"))]
pub fn run_desktop() -> Result<(), cranpose::LaunchError> {
    launcher()
        .with_fonts(roboto_faces())
        .try_run(PerfCompareWindow)
}

/// The desktop window's title: `PERF_TITLE` when a harness set it, else
/// `Cranpose · Layout · tier N` for the tiered screens or the scenario's own
/// title for the rest.
#[cfg(any(target_os = "android", feature = "desktop"))]
fn window_title() -> String {
    let args = launch_args();
    let scenario = Scenario::from_name(args.string("scenario").unwrap_or("feed"));
    if matches!(
        scenario,
        Scenario::Gauntlet | Scenario::Wall | Scenario::Patchwork
    ) {
        let tier = args
            .int("tier")
            .and_then(|value| usize::try_from(value).ok())
            .unwrap_or(5);
        perf_data::window_title("Cranpose", scenario.title(), tier)
    } else {
        perf_data::title_override().unwrap_or_else(|| scenario.title().to_owned())
    }
}

/// A phone-sized window, or for the trading workspace the 1280 × 820
/// window gpui-fast's showcase opens, the size every desktop app gives the
/// gauntlet too.
#[cfg(any(target_os = "android", feature = "desktop"))]
fn launcher() -> AppLauncher {
    let (width, height) = match launch_args().string("scenario") {
        Some("workspace" | "gauntlet" | "wall" | "patchwork") => perf_data::DESKTOP_WINDOW,
        _ => (360, 748),
    };
    AppLauncher::new()
        .with_title(window_title())
        .with_size(width, height)
        .with_log_tag("PerfCompare")
}

/// What `am start` asked for: the scenario and its knobs.
#[derive(Clone, Copy, PartialEq)]
struct Launch {
    scenario: Scenario,
    feed: screens::feed::FeedLoad,
    quotes: usize,
    particles: usize,
    opaque: bool,
    tile_columns: usize,
    tile_rows: usize,
    rows: usize,
    columns: usize,
    depth: usize,
    chips: usize,
    charts: screens::charts::ChartsLoad,
    article: screens::article::ArticleLoad,
    paragraph: screens::paragraph::ParagraphLoad,
    words: screens::words::WordsLoad,
    flings: screens::flings::FlingLoad,
    workspace: screens::workspace::WorkspaceMode,
    gauntlet: screens::gauntlet::GauntletLoad,
    wall: screens::wall::WallLoad,
    patchwork: screens::patchwork::PatchworkLoad,
    still: bool,
}

impl Launch {
    fn from_args() -> Self {
        let args = launch_args();
        let count = |name: &str, default: usize| {
            args.int(name)
                .and_then(|value| usize::try_from(value).ok())
                .unwrap_or(default)
        };
        Self {
            scenario: Scenario::from_name(args.string("scenario").unwrap_or("feed")),
            feed: screens::feed::FeedLoad {
                speed: if args.boolean("still").unwrap_or(false) {
                    0.0
                } else {
                    args.float("speed").unwrap_or(2000.0)
                },
                columns: count("fcols", 1).max(1),
                comments: count("comments", 0),
                scale: args.float("ui").unwrap_or(1.0),
            },
            quotes: count("quotes", 24),
            particles: count("particles", 2000),
            opaque: args.boolean("opaque").unwrap_or(false),
            tile_columns: count("tcols", 6),
            tile_rows: count("trows", 11),
            rows: count("rows", 30),
            columns: count("cols", 12),
            depth: count("depth", 40),
            chips: count("chips", 6),
            charts: screens::charts::ChartsLoad {
                charts: count("charts", 12),
                points: count("points", 100).max(2),
            },
            article: screens::article::ArticleLoad {
                columns: count("fcols", 2),
                rows: count("rows", 30),
                glyphs: count("glyphs", 400),
                scale: args.float("ui").unwrap_or(0.5),
                speed: args.float("speed").unwrap_or(600.0),
            },
            paragraph: screens::paragraph::ParagraphLoad {
                words: count("words", 1800),
                size_sp: args.float("size").unwrap_or(10.0),
            },
            words: screens::words::WordsLoad {
                words: count("words", 1800),
                glow: args.boolean("glow").unwrap_or(false),
            },
            flings: screens::flings::FlingLoad {
                kind: screens::flings::FlingKind::from_name(args.string("mode").unwrap_or("grid")),
                speed: args.float("speed").unwrap_or(6000.0),
                columns: count("fcols", 4).max(1),
                rows: count("rows", 4),
            },
            workspace: screens::workspace::WorkspaceMode::from_name(
                args.string("mode").unwrap_or("quotes"),
            ),
            gauntlet: screens::gauntlet::GauntletLoad {
                tier: count("tier", 5),
                freeze: u32::try_from(count("freeze", 0)).unwrap_or(u32::MAX),
                cycle: u32::try_from(count("cycle", 0)).unwrap_or(u32::MAX),
            },
            wall: screens::wall::WallLoad {
                tier: count("tier", 5),
                freeze: u32::try_from(count("freeze", 0)).unwrap_or(u32::MAX),
            },
            patchwork: screens::patchwork::PatchworkLoad {
                tier: count("tier", 5),
                freeze: u32::try_from(count("freeze", 0)).unwrap_or(u32::MAX),
                chat: ChatSource::from_name(args.string("chat").unwrap_or("")),
            },
            still: args.boolean("still").unwrap_or(false),
        }
    }
}

#[cfg(target_arch = "wasm32")]
thread_local! {
    static FIRST_FRAME_LOGGED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The app as a window launches it: [`PerfCompareApp`], and the
/// `PERF first_frame` line a harness waits for, logged right after the
/// window presented its first frame. The benches draw [`PerfCompareApp`]
/// alone, as they present nothing.
#[cfg(not(target_arch = "wasm32"))]
#[composable]
pub fn PerfCompareWindow() {
    #[cfg(feature = "renderer-wgpu")]
    LaunchedEffect((), async move |_| {
        cranpose::after_first_present(|| log::info!("PERF first_frame"));
    });
    PerfCompareApp();
}

/// The bench layouts and their top bar, picked by the launch arguments.
#[composable]
pub fn PerfCompareApp() {
    let launch = remember(Launch::from_args).with(|launch| *launch);
    let root = Modifier::empty()
        .fill_max_size()
        .background(Color::from_rgb_u8(0xEE, 0xF0, 0xF5));
    // A page logs it as it draws it: the browser shows the frame once the
    // page's callback returns, and a page's harness counts from the first
    // picture at or after the line.
    #[cfg(target_arch = "wasm32")]
    let root = root.draw_behind(|_| {
        if !FIRST_FRAME_LOGGED.with(|logged| logged.replace(true)) {
            log::info!("PERF first_frame");
        }
    });
    Column(root, ColumnSpec::default(), move || {
        // The workspace brings the showcase's own toolbar.
        if launch.scenario != Scenario::Workspace {
            screens::TopBar(launch.scenario.title());
        }
        ScenarioScreen(launch);
    });
}

#[composable]
fn ScenarioScreen(launch: Launch) {
    match launch.scenario {
        Scenario::Feed => screens::feed::FeedScreen(launch.feed),
        Scenario::Ticker => screens::ticker::TickerScreen(launch.quotes),
        Scenario::Particles => screens::particles::ParticlesScreen(launch.particles),
        Scenario::Layers => {
            screens::layers::LayersScreen(launch.opaque, launch.tile_columns, launch.tile_rows);
        }
        Scenario::Blurs
        | Scenario::BlurShader
        | Scenario::BackdropHit
        | Scenario::BackdropMiss
        | Scenario::Shadows
        | Scenario::Borders => EffectScenarioScreen(launch),
        Scenario::Grid | Scenario::GridLayer => {
            let layered = launch.scenario == Scenario::GridLayer;
            screens::heavy::GridScreen(layered, launch.rows, launch.columns);
        }
        Scenario::Deep | Scenario::DeepLayer => {
            let layered = launch.scenario == Scenario::DeepLayer;
            screens::heavy::DeepScreen(layered, launch.depth, launch.chips);
        }
        Scenario::Charts => screens::charts::ChartsScreen(launch.charts),
        Scenario::Counters => {
            screens::counters::CountersScreen(launch.tile_columns, launch.tile_rows);
        }
        Scenario::Article => screens::article::ArticleScreen(launch.article),
        Scenario::Paragraph => screens::paragraph::ParagraphScreen(launch.paragraph),
        Scenario::Labels | Scenario::AtlasLabels => {
            let cell = Modifier::empty().weight(1.0);
            let cell = if launch.scenario == Scenario::AtlasLabels {
                cell.graphics_layer_value(GraphicsLayer {
                    compositing_strategy: cranpose_ui::CompositingStrategy::Offscreen,
                    ..Default::default()
                })
                .background(Color::WHITE)
            } else {
                cell
            };
            screens::labels::LabelsScreen(launch.rows, launch.columns, cell);
        }
        Scenario::Words => screens::words::WordsScreen(launch.words),
        Scenario::Flings => screens::flings::FlingsScreen(launch.flings),
        Scenario::Workspace => screens::workspace::WorkspaceFrame(launch.workspace, launch.still),
        Scenario::Gauntlet => screens::gauntlet::GauntletScreen(launch.gauntlet),
        Scenario::Wall => screens::wall::WallScreen(launch.wall),
        Scenario::Patchwork => screens::patchwork::PatchworkScreen(launch.patchwork),
    }
}

#[composable]
fn EffectScenarioScreen(launch: Launch) {
    match launch.scenario {
        Scenario::Blurs => {
            screens::blurs::BlursScreen(launch.tile_columns, launch.tile_rows);
        }
        Scenario::BlurShader => {
            screens::blurs::BlurShaderScreen(launch.tile_columns, launch.tile_rows);
        }
        Scenario::BackdropHit | Scenario::BackdropMiss => {
            let cached = launch.scenario == Scenario::BackdropHit;
            screens::blurs::BackdropScreen(cached, launch.tile_columns, launch.tile_rows);
        }
        Scenario::Shadows => {
            screens::shadows::ShadowsScreen(launch.tile_columns, launch.tile_rows);
        }
        Scenario::Borders => {
            screens::borders::BordersScreen(launch.tile_columns, launch.tile_rows, launch.depth);
        }
        _ => {}
    }
}

#[cfg(feature = "entry")]
cranpose::android_main! {
    launcher: create_app(),
    content: PerfCompareWindow,
}
