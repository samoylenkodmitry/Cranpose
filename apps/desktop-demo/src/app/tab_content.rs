// Which composable each demo tab shows, and whether it scrolls.

use cranpose_core::MutableState;
use cranpose_ui::{
    composable, BoxSpec, Column, ColumnSpec, LinearArrangement, Modifier, ScrollState,
};

#[cfg(feature = "webview")]
use super::webview;
use super::{
    animations::AnimationsTab,
    async_runtime_example,
    backrooms::BackroomsTab,
    bench_tab::{BenchScreen, BenchTab},
    composition_local_example,
    controls_ui::ControlsUiTab,
    counter_app,
    demo_tab::local_active_tab,
    documentation, file_picker_tab,
    floating_windows::FloatingWindowsTab,
    glass_feed::GlassFeedTab,
    glass_tiles::GlassTilesTab,
    images::images_tab,
    interactive_anim::InteractiveAnimTab,
    lazy_list::lazy_list_example,
    liquid_ui::LiquidUiTab,
    markdown_viewer_tab, mineswapper2,
    modifier_showcase::modifier_showcase_tab,
    performance_dashboard,
    recomposition_lab::RecompositionLabTab,
    recursive_layout_example, room,
    rotary::rotary_tab,
    shader_rect::ShaderRectTab,
    shaders::ShadersTab,
    source_view::SourcePanel,
    text_input_example,
    text_showcase::TextShowcaseTab,
    wear,
    web_fetch::web_fetch_example,
    xkcd::xkcd_tab,
    DemoTab, HackerNewsTab, StartupSelection, WszTab, WszTabState, DEMO_TAB_INFO,
};

#[composable]
pub(super) fn TabContent(
    active_tab: MutableState<DemoTab>,
    startup: StartupSelection,
    wsz_tab_state: WszTabState,
    showing_source: MutableState<bool>,
    modifier: Modifier,
) {
    let active = active_tab.get();
    let title = DEMO_TAB_INFO
        .iter()
        .find(|info| info.tab == active)
        .map_or("Demo", |info| info.label);
    cranpose_ui::Box(
        modifier.clip_to_bounds().pane_title(title),
        BoxSpec::default(),
        move || {
            if showing_source.get() {
                SourcePanel(active);
                return;
            }
            let provided = local_active_tab().provides(Some(active_tab));
            cranpose_core::CompositionLocalProvider([provided], move || {
                cranpose_core::with_key(&active, || {
                    if tab_requires_scroll(active) {
                        ScrollableTab(move || {
                            render_active_tab(active, startup, wsz_tab_state);
                        });
                    } else {
                        render_active_tab(active, startup, wsz_tab_state);
                    }
                });
            });
        },
    );
}

#[composable]
pub(crate) fn ScrollableTab(content: impl FnMut() + 'static) {
    let scroll_state = cranpose_core::remember(|| ScrollState::new(0.0)).with(|s| *s);
    let modifier = Modifier::empty()
        .fill_max_size()
        .vertical_scroll(scroll_state, false);
    Column(
        modifier,
        ColumnSpec::new().vertical_arrangement(LinearArrangement::SpacedBy(16.0)),
        content,
    );
}

const fn is_scene_tab(tab: DemoTab) -> bool {
    matches!(
        tab,
        DemoTab::Room
            | DemoTab::Xr
            | DemoTab::Backrooms
            | DemoTab::Tv
            | DemoTab::Music
            | DemoTab::Explainer
            | DemoTab::Droste
            | DemoTab::VideoPlayground
    )
}

pub(super) fn tab_requires_scroll(tab: DemoTab) -> bool {
    if is_scene_tab(tab) {
        return false;
    }
    !matches!(
        tab,
        DemoTab::HackerNews
            | DemoTab::Performance
            | DemoTab::Gauntlet
            | DemoTab::StillWall
            | DemoTab::Patchwork
            | DemoTab::Animations
            | DemoTab::RecompositionLab
            | DemoTab::WebView
            | DemoTab::Guide
            | DemoTab::LazyList
            | DemoTab::Wsz
            | DemoTab::MarkdownViewer
            | DemoTab::Liquid
            | DemoTab::GlassFeed
            | DemoTab::GlassTiles
    )
}

#[composable]
pub(super) fn render_active_tab(
    active: DemoTab,
    startup: StartupSelection,
    wsz_tab_state: WszTabState,
) {
    match active {
        DemoTab::Guide => documentation::GuideTab(None),
        DemoTab::Counter => counter_app(),
        DemoTab::CompositionLocal => composition_local_example(),
        DemoTab::Async => async_runtime_example(),
        DemoTab::Animations => AnimationsTab(),
        DemoTab::InteractiveAnim => InteractiveAnimTab(),
        DemoTab::WebFetch => web_fetch_example(),
        DemoTab::WebView => {
            #[cfg(feature = "webview")]
            webview::WebViewTab();
            #[cfg(not(feature = "webview"))]
            UnsupportedTabPlaceholder("WebView", "webview");
        }
        DemoTab::TextInput => text_input_example(),
        DemoTab::Layout => recursive_layout_example(),
        DemoTab::ModifierShowcase => modifier_showcase_tab(),
        DemoTab::LazyList => lazy_list_example(),
        DemoTab::Mineswapper2 => mineswapper2::mineswapper2_tab(),
        DemoTab::RecompositionLab => RecompositionLabTab(),
        DemoTab::FloatingWindows => FloatingWindowsTab(),
        DemoTab::FilePicker => file_picker_tab(),
        DemoTab::Rotary => rotary_tab(),
        DemoTab::Wear => wear::wear_tab(),
        _ => render_showcase_tab(active, startup, wsz_tab_state),
    }
}

#[composable]
fn render_showcase_tab(active: DemoTab, startup: StartupSelection, wsz_tab_state: WszTabState) {
    if is_scene_tab(active) {
        render_scene_tab(active);
        return;
    }
    match active {
        DemoTab::HackerNews => HackerNewsTab(),
        DemoTab::Performance => performance_dashboard::PerformanceTab(),
        DemoTab::Gauntlet | DemoTab::StillWall | DemoTab::Patchwork => {
            if let Some(screen) = BenchScreen::of(active) {
                BenchTab(screen);
            }
        }
        DemoTab::Images => images_tab(),
        DemoTab::Text => TextShowcaseTab(),
        DemoTab::Wsz => WszTab(wsz_tab_state),
        DemoTab::Xkcd => xkcd_tab(),
        DemoTab::Shaders => ShadersTab(startup.initial_shader_section),
        DemoTab::ShaderRect => ShaderRectTab(),
        DemoTab::Controls => ControlsUiTab(),
        DemoTab::MarkdownViewer => markdown_viewer_tab(),
        DemoTab::Liquid => LiquidUiTab(),
        DemoTab::GlassFeed => GlassFeedTab(),
        DemoTab::GlassTiles => GlassTilesTab(),
        _ => {}
    }
}

// The tabs that fill the pane with a scene of their own.
#[composable]
fn render_scene_tab(active: DemoTab) {
    match active {
        DemoTab::Room => room::RoomTab(),
        DemoTab::Xr => super::xr::XrTab(),
        DemoTab::Backrooms => BackroomsTab(),
        DemoTab::Tv => super::tv::TvTab(),
        DemoTab::Music => super::music::MusicTab(),
        DemoTab::Explainer => super::explainer::ExplainerTab(),
        DemoTab::Droste => super::droste::DrosteTab(),
        DemoTab::VideoPlayground => {
            #[cfg(feature = "video")]
            super::video_playground::VideoPlaygroundTab();
            #[cfg(not(feature = "video"))]
            UnsupportedTabPlaceholder("Video Playground", "video");
        }
        _ => {}
    }
}

#[cfg(not(all(feature = "webview", feature = "video")))]
#[composable]
fn UnsupportedTabPlaceholder(title: &'static str, feature: &'static str) {
    use cranpose_ui::{Alignment, Color, Text, TextStyle};

    cranpose_ui::Box(
        Modifier::empty().fill_max_size().padding(24.0),
        BoxSpec::default().content_alignment(Alignment::CENTER),
        move || {
            Column(
                Modifier::empty()
                    .background(Color::rgba(0.11, 0.14, 0.21, 0.92))
                    .rounded_corners(16.0)
                    .padding(24.0),
                ColumnSpec::new().vertical_arrangement(LinearArrangement::SpacedBy(8.0)),
                move || {
                    Text(
                        format!("{title} is unavailable on this host"),
                        Modifier::empty(),
                        TextStyle::default(),
                    );
                    Text(
                        format!("Rebuild with feature `{feature}` to enable this tab."),
                        Modifier::empty(),
                        TextStyle::default(),
                    );
                },
            );
        },
    );
}
