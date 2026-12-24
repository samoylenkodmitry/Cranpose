use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::Instant,
};

use cranpose_app_shell::AppShell;
use cranpose_core::{location_key, remember};
use cranpose_foundation::lazy::{LazyItems, LazyListScope, LazyListState, rememberLazyListState};
use cranpose_liquid::{
    LiquidCard, LiquidListRow, LiquidListRowSpec, LiquidPullToRefreshBox, LiquidScrollEdge,
    LiquidScrollEdgeEffect, LiquidScrollEdgeEffectStyle, LiquidTabBar, LiquidTabBarSpec,
    LiquidTheme, LiquidThemeSpec, LiquidToggle, SchemeMode, icons as liquid_icons,
    liquid_typography,
};
use cranpose_render_wgpu::{
    CancelReason, GpuMemoryBudget, PresentOutcome, RenderStatsSnapshot, WgpuRenderer,
};
use cranpose_ui::{
    Alignment, Box, BoxSpec, Color, Column, ColumnSpec, ContentScale, HorizontalAlignment, Image,
    LayerShape, LazyColumn, LazyColumnSpec, LinearArrangement, Modifier, PaddingValues,
    RoundedCornerShape, Row, RowSpec, ScrollState, Size, SwipeToDismiss, SwipeToDismissSpec, Text,
    TextStyle, VerticalAlignment, composable,
};
use cranpose_ui_graphics::{
    Brush, CornerRadii, Dp, GradientBlurDirection, GradientBlurProfile, GraphicsLayer, ImageBitmap,
    Point,
};

const PHONE_SCALE: u32 = 3;
const CARD_VIEWPORT_W: u32 = 440;
const CARD_VIEWPORT_H: u32 = 956;
const SNIPPETS_VIEWPORT_W: u32 = 440;
const SNIPPETS_VIEWPORT_H: u32 = 280;
const SNIPPETS_PARTIAL_OFFSET_Y: f32 = 120.0;
pub(super) const KEYBOARD_BUDGET_BYTES: u64 = 14 * 1024 * 1024;
const SECTION_COUNT: usize = 16;
const ROWS_PER_SECTION: usize = 4;
const SNIPPET_COUNT: usize = 40;
const BANDS: [Color; 3] = [
    Color(0.1, 0.4, 0.7, 1.0),
    Color(0.9, 0.5, 0.2, 1.0),
    Color(0.2, 0.2, 0.25, 1.0),
];

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum LiquidBackdrop {
    Solid,
    // A band of color under each card, which scrolls with it.
    #[allow(dead_code, reason = "the benchmark does not scroll over bands")]
    Bands,
    AuroraWithEdge,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum GlassUnderlay {
    None,
    ThirtyKeys,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum RowControl {
    Plain,
    WithToggle,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SnippetsFrame {
    Full,
    Partial,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct ReceiptHomeConfig {
    pub(super) drop_shadow: bool,
    pub(super) nested_thumb_clip: bool,
    pub(super) read_first_visible: bool,
    pub(super) top_blur: bool,
    pub(super) tab_bar: bool,
}

#[derive(Clone, Copy)]
pub(super) enum ScrollScene {
    LiquidCards(LiquidBackdrop, RowControl),
    Snippets {
        underlay: GlassUnderlay,
        frame: SnippetsFrame,
        alpha_u8: u8,
        budget_bytes: Option<u64>,
    },
    ReceiptHome(ReceiptHomeConfig),
}

pub(super) struct ScrollSample {
    pub(super) median_ms: f64,
    pub(super) cpu_median_ms: f64,
    pub(super) stats: RenderStatsSnapshot,
}

#[composable]
fn liquid_list_row_body(section: usize, row: usize, control: RowControl) {
    if matches!(control, RowControl::WithToggle) && row.is_multiple_of(2) {
        Row(
            Modifier::empty().fill_max_width(),
            RowSpec::default()
                .horizontal_arrangement(LinearArrangement::SpaceBetween)
                .vertical_alignment(VerticalAlignment::CenterVertically),
            move || {
                Text(
                    format!("Setting item {section}.{row}"),
                    Modifier::empty(),
                    TextStyle::default(),
                );
                LiquidToggle(Modifier::empty(), (section + row).is_multiple_of(2), |_| {});
            },
        );
    } else {
        Text(
            format!("Setting item {section}.{row}"),
            Modifier::empty(),
            TextStyle::default(),
        );
    }
}

#[composable]
fn liquid_cards_content(backdrop: LiquidBackdrop, control: RowControl, scroll: ScrollState) {
    let width = CARD_VIEWPORT_W as f32;
    let height = CARD_VIEWPORT_H as f32;
    let background =
        match backdrop {
            LiquidBackdrop::Solid | LiquidBackdrop::Bands => Modifier::empty()
                .size_points(width, height)
                .background(Color::rgba(0.95, 0.95, 0.97, 1.0)),
            LiquidBackdrop::AuroraWithEdge => Modifier::empty()
                .size_points(width, height)
                .draw_behind(|scope| {
                    let size = scope.size();
                    scope.draw_rect(Brush::vertical_gradient(
                        vec![
                            Color::rgba(0.92, 0.94, 0.98, 1.0),
                            Color::rgba(0.84, 0.88, 0.95, 1.0),
                        ],
                        0.0,
                        size.height.max(1.0),
                    ));
                    scope.draw_rect(Brush::radial_gradient(
                        vec![
                            Color::rgba(0.04, 0.48, 1.0, 0.14),
                            Color::rgba(0.04, 0.48, 1.0, 0.0),
                        ],
                        Point::new(size.width * 0.16, size.height * 0.10),
                        size.width.max(size.height) * 0.62,
                    ));
                }),
        };
    LiquidTheme(LiquidThemeSpec::system(SchemeMode::Light), move || {
        Box(background, BoxSpec::default(), move || {
            Column(
                Modifier::empty()
                    .fill_max_size()
                    .clip_to_bounds()
                    .vertical_scroll(scroll, false)
                    .padding_each(16.0, 10.0, 16.0, 20.0),
                ColumnSpec::default().vertical_arrangement(LinearArrangement::spaced_by(16.0)),
                move || {
                    for section in 0..SECTION_COUNT {
                        let page = match backdrop {
                            LiquidBackdrop::Bands => {
                                Modifier::empty().background(BANDS[section % BANDS.len()])
                            }
                            LiquidBackdrop::Solid | LiquidBackdrop::AuroraWithEdge => {
                                Modifier::empty()
                            }
                        };
                        titled_glass_card(section, control, page);
                    }
                },
            );
            if matches!(backdrop, LiquidBackdrop::AuroraWithEdge) {
                LiquidScrollEdgeEffect(
                    Modifier::empty().fill_max_width().height(54.0),
                    LiquidScrollEdge::Top,
                    LiquidScrollEdgeEffectStyle::Soft,
                );
            }
        });
    });
}

#[composable]
fn titled_glass_card(section: usize, control: RowControl, page: Modifier) {
    Column(page.fill_max_width(), ColumnSpec::default(), move || {
        Text(
            format!("SECTION {section}"),
            Modifier::empty().padding_each(20.0, 0.0, 20.0, 6.0),
            liquid_typography().footnote,
        );
        LiquidCard(Modifier::empty().fill_max_width(), move || {
            Column(
                Modifier::empty().fill_max_width(),
                ColumnSpec::default(),
                move || {
                    for row in 0..ROWS_PER_SECTION {
                        LiquidListRow(
                            Modifier::empty(),
                            LiquidListRowSpec::default().with_separator(row + 1 < ROWS_PER_SECTION),
                            || {},
                            move || liquid_list_row_body(section, row, control),
                        );
                    }
                },
            );
        });
    });
}

#[composable]
fn glass_key_grid() {
    Column(
        Modifier::empty()
            .fill_max_size()
            .padding_each(4.0, 8.0, 4.0, 8.0),
        ColumnSpec::default().vertical_arrangement(LinearArrangement::spaced_by(6.0)),
        || {
            for row in 0..3_usize {
                Row(
                    Modifier::empty().fill_max_width().height(56.0),
                    RowSpec::default().horizontal_arrangement(LinearArrangement::spaced_by(4.0)),
                    move || {
                        for col in 0..10_usize {
                            let letter = char::from(
                                b'A' + u8::try_from((row * 10 + col) % 26)
                                    .expect("alphabet index fits u8"),
                            );
                            LiquidCard(
                                Modifier::empty().weight(1.0).fill_max_height(),
                                move || {
                                    Text(
                                        letter.to_string(),
                                        Modifier::empty(),
                                        TextStyle::default(),
                                    );
                                },
                            );
                        }
                    },
                );
            }
        },
    );
}

#[composable]
fn snippets_content(
    underlay: GlassUnderlay,
    frame: SnippetsFrame,
    alpha_u8: u8,
    scroll: ScrollState,
) {
    let width = SNIPPETS_VIEWPORT_W as f32;
    let panel_height = SNIPPETS_VIEWPORT_H as f32;
    let viewport_height = match frame {
        SnippetsFrame::Full => panel_height,
        SnippetsFrame::Partial => CARD_VIEWPORT_H as f32,
    };
    let panel_offset_y = match frame {
        SnippetsFrame::Full => 0.0,
        SnippetsFrame::Partial => SNIPPETS_PARTIAL_OFFSET_Y,
    };
    LiquidTheme(LiquidThemeSpec::system(SchemeMode::Dark), move || {
        Box(
            Modifier::empty()
                .size_points(width, viewport_height)
                .background(Color::rgba(0.05, 0.06, 0.10, 1.0)),
            BoxSpec::default(),
            move || {
                Box(
                    Modifier::empty()
                        .offset(0.0, panel_offset_y)
                        .size_points(width, panel_height)
                        .clip_to_bounds()
                        .draw_behind(|scope| {
                            let size = scope.size();
                            scope.draw_rect(Brush::vertical_gradient(
                                vec![
                                    Color::rgba(0.08, 0.10, 0.18, 1.0),
                                    Color::rgba(0.14, 0.10, 0.22, 1.0),
                                ],
                                0.0,
                                size.height,
                            ));
                        }),
                    BoxSpec::default(),
                    move || {
                        if matches!(underlay, GlassUnderlay::ThirtyKeys) {
                            glass_key_grid();
                        }
                        let panel_bg = Color::rgba(
                            11.0 / 255.0,
                            14.0 / 255.0,
                            21.0 / 255.0,
                            f32::from(alpha_u8) / 255.0,
                        );
                        let row_bg =
                            Color::rgba(36.0 / 255.0, 46.0 / 255.0, 62.0 / 255.0, 242.0 / 255.0);
                        let border =
                            Color::rgba(138.0 / 255.0, 178.0 / 255.0, 228.0 / 255.0, 210.0 / 255.0);
                        Box(
                            Modifier::empty()
                                .size_points(width, panel_height)
                                .background(panel_bg)
                                .border(1.25, border, RoundedCornerShape::uniform(6.0)),
                            BoxSpec::default(),
                            move || {
                                Column(
                                    Modifier::empty()
                                        .fill_max_size()
                                        .padding_each(8.0, 38.0, 8.0, 8.0)
                                        .clip_to_bounds()
                                        .vertical_scroll(scroll, false),
                                    ColumnSpec::default()
                                        .vertical_arrangement(LinearArrangement::spaced_by(6.0)),
                                    move || {
                                        for index in 0..SNIPPET_COUNT {
                                            let text =
                                                format!("Saved snippet #{index}: quick reply");
                                            Row(
                                                Modifier::empty()
                                                    .fill_max_width()
                                                    .height(34.0)
                                                    .rounded_corners(8.0)
                                                    .background(row_bg)
                                                    .padding_horizontal(10.0),
                                                RowSpec::default(),
                                                move || {
                                                    Text(
                                                        text.clone(),
                                                        Modifier::empty(),
                                                        TextStyle::default(),
                                                    );
                                                },
                                            );
                                        }
                                    },
                                );
                            },
                        );
                    },
                );
            },
        );
    });
}

pub(super) fn create_rgba_target(
    device: &wgpu::Device,
    label: &str,
    width: u32,
    height: u32,
) -> (wgpu::Texture, wgpu::TextureView) {
    let usage = wgpu::TextureUsages::RENDER_ATTACHMENT
        | wgpu::TextureUsages::COPY_SRC
        | wgpu::TextureUsages::COPY_DST;
    let texture = device.create_texture(&cranpose_render_wgpu::texture_2d_descriptor(
        Some(label),
        (width, height),
        wgpu::TextureFormat::Rgba8Unorm,
        usage,
    ));
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    (texture, view)
}

fn make_swapchain(
    device: &wgpu::Device,
    width: u32,
    height: u32,
) -> Vec<(wgpu::Texture, wgpu::TextureView)> {
    (0..3)
        .map(|_| create_rgba_target(device, "liquid_scroll swapchain", width, height))
        .collect()
}

fn sample_thumbnail(index: usize) -> ImageBitmap {
    let side_u8 = 56_u8;
    let side = usize::from(side_u8);
    let mut rgba = vec![0_u8; side * side * 4];
    let idx = u8::try_from(index % 256).unwrap_or(0);
    for y in 0..side_u8 {
        for x in 0..side_u8 {
            let offset = (usize::from(y) * side + usize::from(x)) * 4;
            rgba[offset] = x.wrapping_mul(4).wrapping_add(idx.wrapping_mul(13));
            rgba[offset + 1] = y.wrapping_mul(4).wrapping_add(idx.wrapping_mul(29));
            rgba[offset + 2] = 190;
            rgba[offset + 3] = 255;
        }
    }
    ImageBitmap::from_rgba8(u32::from(side_u8), u32::from(side_u8), rgba).expect("thumbnail bitmap")
}

#[composable]
fn receipt_home_card(
    config: ReceiptHomeConfig,
    index: usize,
    thumb: ImageBitmap,
    surface: Color,
    fill: Color,
) {
    let mut card = Modifier::empty();
    if config.drop_shadow {
        card = card.drop_shadow(
            LayerShape::Rounded(RoundedCornerShape::uniform(16.0)),
            |shadow| {
                shadow.radius = 12.0;
                shadow.offset.y = 2.0;
                shadow.color = Color::BLACK.with_alpha(0.06);
            },
        );
    }
    let card = card
        .rounded_corners(16.0)
        .draw_behind(move |scope| {
            scope.draw_round_rect(Brush::solid(surface), CornerRadii::uniform(16.0));
        })
        .graphics_layer(GraphicsLayer::default)
        .fill_max_width()
        .padding(12.0);
    Column(
        Modifier::empty().fill_max_width(),
        ColumnSpec::default(),
        move || {
            let thumb = thumb.clone();
            Row(
                card.clone(),
                RowSpec::default()
                    .horizontal_arrangement(LinearArrangement::spaced_by(12.0))
                    .vertical_alignment(VerticalAlignment::CenterVertically),
                move || {
                    let thumb = thumb.clone();
                    let img_mod = if config.nested_thumb_clip {
                        Modifier::empty().fill_max_size().rounded_corners(12.0)
                    } else {
                        Modifier::empty().fill_max_size()
                    };
                    Box(
                        Modifier::empty()
                            .size(Size::new(56.0, 56.0))
                            .rounded_corners(12.0)
                            .background(fill),
                        BoxSpec::default().content_alignment(Alignment::CENTER),
                        move || {
                            Image(
                                thumb.clone(),
                                None,
                                img_mod.clone(),
                                Alignment::CENTER,
                                ContentScale::Crop,
                                1.0,
                                None,
                            );
                        },
                    );
                    Column(
                        Modifier::empty().weight(1.0),
                        ColumnSpec::default()
                            .vertical_arrangement(LinearArrangement::spaced_by(4.0)),
                        move || {
                            Text(
                                format!("Idea Marketi doo #{index}"),
                                Modifier::empty(),
                                TextStyle::default(),
                            );
                            Text(
                                format!("Groceries · Dec {}, 2026", (index % 28) + 1),
                                Modifier::empty(),
                                TextStyle::default(),
                            );
                        },
                    );
                    Text(
                        format!("дин {:.2}", 420.0 + index as f64 * 17.5),
                        Modifier::empty(),
                        TextStyle::default(),
                    );
                },
            );
            Box(Modifier::empty().height(8.0), BoxSpec::default(), || {});
        },
    );
}

#[composable]
fn receipt_home_top_blur(ink: Color) {
    Box(
        Modifier::empty()
            .fill_max_width()
            .height(80.0)
            .alignInBox(Alignment::new(
                HorizontalAlignment::CenterHorizontally,
                VerticalAlignment::Top,
            ))
            .backdrop_gradient_blur(
                Dp(18.0),
                Dp(0.35),
                GradientBlurDirection::TopToBottom,
                GradientBlurProfile::GAUSSIAN,
            )
            .draw_behind(move |scope| {
                scope.draw_rect(Brush::vertical_gradient(
                    vec![
                        ink.with_alpha(0.86),
                        ink.with_alpha(0.48),
                        ink.with_alpha(0.0),
                    ],
                    0.0,
                    scope.size().height,
                ));
            }),
        BoxSpec::default(),
        || {},
    );
}

#[composable]
fn receipt_home_tab_bar() {
    Box(
        Modifier::empty()
            .alignInBox(Alignment::new(
                HorizontalAlignment::CenterHorizontally,
                VerticalAlignment::Bottom,
            ))
            .fill_max_width()
            .height(84.0)
            .padding_each(8.0, 0.0, 8.0, 12.0),
        BoxSpec::default().content_alignment(Alignment::new(
            HorizontalAlignment::CenterHorizontally,
            VerticalAlignment::Bottom,
        )),
        || {
            LiquidTabBar(
                Modifier::empty(),
                LiquidTabBarSpec::new(76.0),
                0,
                |_| {},
                |scope| {
                    scope.tab(liquid_icons::DOCUMENT, "Library");
                    scope.tab(liquid_icons::SHOPPING_BAG, "Items");
                    scope.tab(liquid_icons::CAMERA, "Scan");
                    scope.tab(liquid_icons::GRID, "Insights");
                    scope.tab(liquid_icons::SETTINGS, "Settings");
                },
            );
        },
    );
}

#[composable]
fn receipt_home_content(
    config: ReceiptHomeConfig,
    list_state: LazyListState,
    thumbs: Rc<Vec<ImageBitmap>>,
) {
    let width = CARD_VIEWPORT_W as f32;
    let height = CARD_VIEWPORT_H as f32;
    let ink = Color::rgba(0.012, 0.047, 0.067, 1.0);
    let surface = Color::rgba(0.035, 0.110, 0.141, 0.94);
    let fill = Color::rgba(0.925, 0.996, 1.0, 0.10);
    let active_idx = if config.read_first_visible {
        list_state.first_visible_item_index()
    } else {
        0
    };
    LiquidTheme(
        LiquidThemeSpec::system_with_accent(SchemeMode::Dark, Color::rgba(0.13, 0.83, 0.93, 1.0)),
        move || {
            let thumbs = Rc::clone(&thumbs);
            Box(
                Modifier::empty().size_points(width, height).background(ink),
                BoxSpec::default(),
                move || {
                    let thumbs = Rc::clone(&thumbs);
                    LiquidPullToRefreshBox(
                        Modifier::empty().fill_max_size(),
                        false,
                        "Refresh",
                        || {},
                        move || {
                            let thumbs = Rc::clone(&thumbs);
                            LazyColumn(
                                Modifier::empty()
                                    .fill_max_size()
                                    .padding_each(16.0, 0.0, 16.0, 0.0),
                                list_state,
                                LazyColumnSpec::default()
                                    .content_padding(PaddingValues::new(0.0, 56.0, 0.0, 96.0)),
                                move |scope| {
                                    let thumbs = Rc::clone(&thumbs);
                                    scope.items(
                                        LazyItems::new(120).key(|index| index as u64 + 1000),
                                        move |index| {
                                            let thumb = thumbs[index % thumbs.len()].clone();
                                            SwipeToDismiss(
                                                Modifier::empty().fill_max_width(),
                                                SwipeToDismissSpec::default()
                                                    .with_key(index as u64 + 1000),
                                                || {},
                                                move || {
                                                    receipt_home_card(
                                                        config,
                                                        index,
                                                        thumb.clone(),
                                                        surface,
                                                        fill,
                                                    );
                                                },
                                            );
                                        },
                                    );
                                },
                            );
                        },
                    );
                    if config.read_first_visible {
                        Box(
                            Modifier::empty()
                                .alignInBox(Alignment::TOP_END)
                                .padding(8.0),
                            BoxSpec::default(),
                            move || {
                                Text(
                                    format!("idx {active_idx}"),
                                    Modifier::empty(),
                                    TextStyle::default(),
                                );
                            },
                        );
                    }
                    if config.top_blur {
                        receipt_home_top_blur(ink);
                    }
                    if config.tab_bar {
                        receipt_home_tab_bar();
                    }
                },
            );
        },
    );
}

fn scene_viewport(scene: ScrollScene) -> (u32, u32) {
    match scene {
        ScrollScene::LiquidCards(_, _)
        | ScrollScene::ReceiptHome(_)
        | ScrollScene::Snippets {
            frame: SnippetsFrame::Partial,
            ..
        } => (CARD_VIEWPORT_W, CARD_VIEWPORT_H),
        ScrollScene::Snippets {
            frame: SnippetsFrame::Full,
            ..
        } => (SNIPPETS_VIEWPORT_W, SNIPPETS_VIEWPORT_H),
    }
}

// The points of a scroll a frame. The bands move by whole pixels, as under a
// finger, so the backdrop of each card stays the same.
fn scroll_step(scene: ScrollScene) -> f32 {
    match scene {
        ScrollScene::LiquidCards(LiquidBackdrop::Bands, _) => 17.0,
        ScrollScene::LiquidCards(_, _)
        | ScrollScene::ReceiptHome(_)
        | ScrollScene::Snippets { .. } => 17.3,
    }
}

fn build_scroll_shell(
    renderer: WgpuRenderer,
    scene: ScrollScene,
    (logical_w, logical_h): (u32, u32),
    (pixel_w, pixel_h): (u32, u32),
) -> (
    AppShell<WgpuRenderer>,
    Option<ScrollState>,
    Option<LazyListState>,
) {
    let scroll_slot: Rc<RefCell<Option<ScrollState>>> = Rc::new(RefCell::new(None));
    let scroll_writer = Rc::clone(&scroll_slot);
    let lazy_slot: Rc<RefCell<Option<LazyListState>>> = Rc::new(RefCell::new(None));
    let lazy_writer = Rc::clone(&lazy_slot);
    let thumbs = Rc::new((0..16).map(sample_thumbnail).collect::<Vec<_>>());
    let mut shell = AppShell::new_with_size_and_density(
        renderer,
        location_key(file!(), line!(), column!()),
        move || match scene {
            ScrollScene::LiquidCards(backdrop, control) => {
                let scroll = remember(|| ScrollState::new(0.0)).with(|state| *state);
                *scroll_writer.borrow_mut() = Some(scroll);
                liquid_cards_content(backdrop, control, scroll);
            }
            ScrollScene::Snippets {
                underlay,
                frame,
                alpha_u8,
                ..
            } => {
                let scroll = remember(|| ScrollState::new(0.0)).with(|state| *state);
                *scroll_writer.borrow_mut() = Some(scroll);
                snippets_content(underlay, frame, alpha_u8, scroll);
            }
            ScrollScene::ReceiptHome(config) => {
                let list_state = rememberLazyListState();
                *lazy_writer.borrow_mut() = Some(list_state);
                receipt_home_content(config, list_state, Rc::clone(&thumbs));
            }
        },
        (pixel_w, pixel_h),
        (logical_w as f32, logical_h as f32),
        PHONE_SCALE as f32,
    );
    shell.update();
    let scroll = *scroll_slot.borrow();
    let lazy = *lazy_slot.borrow();
    (shell, scroll, lazy)
}

pub(super) fn run_scroll_scene(
    mut renderer: WgpuRenderer,
    scene: ScrollScene,
    warmup: u32,
    frames: u32,
    capture_last: impl FnOnce(&wgpu::Device, &wgpu::Queue, &wgpu::Texture),
) -> ScrollSample {
    if let ScrollScene::Snippets {
        budget_bytes: Some(bytes),
        ..
    } = scene
    {
        renderer.set_memory_budget(GpuMemoryBudget::new(bytes));
    }
    let device = renderer.try_device().expect("renderer device").clone();
    let queue = renderer
        .try_queue_for_tests()
        .expect("renderer queue")
        .clone();
    let (logical_w, logical_h) = scene_viewport(scene);
    let (pixel_w, pixel_h) = (logical_w * PHONE_SCALE, logical_h * PHONE_SCALE);
    let swap = make_swapchain(&device, pixel_w, pixel_h);
    let (mut shell, scroll, lazy) =
        build_scroll_shell(renderer, scene, (logical_w, logical_h), (pixel_w, pixel_h));
    let frame_index = Cell::new(0_u32);
    let render_step = |shell: &mut AppShell<WgpuRenderer>| -> (usize, f64) {
        let index = frame_index.get();
        frame_index.set(index + 1);
        let cpu_start = Instant::now();
        shell.update();
        let cpu_ms = cpu_start.elapsed().as_secs_f64() * 1000.0;
        let slot = usize::try_from(index % 3).expect("slot fits usize");
        let behind = PresentOutcome::Cancelled(CancelReason::UploadsBehind);
        while shell
            .renderer()
            .render_swapchain_image_for_tests(
                &swap[slot].0,
                &swap[slot].1,
                index % 3,
                3,
                index >= 3,
            )
            .expect("frame render succeeds")
            == behind
        {
            drop(device.poll(wgpu::PollType::wait_indefinitely()));
        }
        let _poll = device.poll(wgpu::PollType::wait_indefinitely());
        (slot, cpu_ms)
    };
    for _ in 0..warmup {
        render_step(&mut shell);
    }
    let count = frames.max(1);
    let mut times_ms = Vec::with_capacity(usize::try_from(count).expect("frames fit usize"));
    let mut cpu_times_ms = Vec::with_capacity(usize::try_from(count).expect("frames fit usize"));
    let mut last_slot = 0_usize;
    let mut last_stats = None;
    for step in 0..count {
        shell.debug_enter_app_context(|| {
            if let Some(scroll) = scroll {
                scroll.dispatch_raw_delta(scroll_step(scene));
            } else if let Some(lazy) = lazy {
                lazy.dispatch_scroll_delta(-31.7);
            }
        });
        let start = Instant::now();
        let (slot, cpu_ms) = render_step(&mut shell);
        times_ms.push(start.elapsed().as_secs_f64() * 1000.0);
        cpu_times_ms.push(cpu_ms);
        if step + 1 == count {
            last_slot = slot;
            last_stats = shell.renderer().last_frame_stats();
        }
    }
    times_ms.sort_by(f64::total_cmp);
    cpu_times_ms.sort_by(f64::total_cmp);
    capture_last(&device, &queue, &swap[last_slot].0);
    ScrollSample {
        median_ms: times_ms[times_ms.len() / 2],
        cpu_median_ms: cpu_times_ms[cpu_times_ms.len() / 2],
        stats: last_stats.expect("recorded frame stats"),
    }
}
