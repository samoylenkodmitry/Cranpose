use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::Instant,
};

use cranpose_app_shell::AppShell;
use cranpose_core::{location_key, remember};
use cranpose_liquid::{
    LiquidCard, LiquidListRow, LiquidListRowSpec, LiquidListSection, LiquidScrollEdge,
    LiquidScrollEdgeEffect, LiquidScrollEdgeEffectStyle, LiquidTheme, LiquidThemeSpec,
    LiquidToggle, SchemeMode,
};
use cranpose_render_wgpu::{
    CancelReason, GpuMemoryBudget, PresentOutcome, RenderStatsSnapshot, WgpuRenderer,
};
use cranpose_ui::{
    Box, BoxSpec, Color, Column, ColumnSpec, LinearArrangement, Modifier, RoundedCornerShape, Row,
    RowSpec, ScrollState, Text, TextStyle, VerticalAlignment, composable,
};
use cranpose_ui_graphics::{Brush, Point};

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
const SCROLL_DELTA_PT: f32 = 17.3;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum LiquidBackdrop {
    Solid,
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

#[derive(Clone, Copy)]
pub(super) enum ScrollScene {
    LiquidCards(LiquidBackdrop, RowControl),
    Snippets {
        underlay: GlassUnderlay,
        frame: SnippetsFrame,
        alpha_u8: u8,
        budget_bytes: Option<u64>,
    },
}

pub(super) struct ScrollSample {
    pub(super) median_ms: f64,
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
            LiquidBackdrop::Solid => Modifier::empty()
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
                        LiquidListSection(
                            Modifier::empty().fill_max_width(),
                            format!("Section {section}"),
                            move || {
                                for row in 0..ROWS_PER_SECTION {
                                    LiquidListRow(
                                        Modifier::empty(),
                                        LiquidListRowSpec::default()
                                            .with_separator(row + 1 < ROWS_PER_SECTION),
                                        || {},
                                        move || liquid_list_row_body(section, row, control),
                                    );
                                }
                            },
                        );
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

fn scene_viewport(scene: ScrollScene) -> (u32, u32) {
    match scene {
        ScrollScene::LiquidCards(_, _)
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
    let scroll_slot: Rc<RefCell<Option<ScrollState>>> = Rc::new(RefCell::new(None));
    let scroll_writer = Rc::clone(&scroll_slot);
    let mut shell = AppShell::new_with_size_and_density(
        renderer,
        location_key(file!(), line!(), column!()),
        move || {
            let scroll = remember(|| ScrollState::new(0.0)).with(|state| *state);
            *scroll_writer.borrow_mut() = Some(scroll);
            match scene {
                ScrollScene::LiquidCards(backdrop, control) => {
                    liquid_cards_content(backdrop, control, scroll);
                }
                ScrollScene::Snippets {
                    underlay,
                    frame,
                    alpha_u8,
                    ..
                } => snippets_content(underlay, frame, alpha_u8, scroll),
            }
        },
        (pixel_w, pixel_h),
        (logical_w as f32, logical_h as f32),
        PHONE_SCALE as f32,
    );
    shell.update();
    let scroll = (*scroll_slot.borrow()).expect("scroll state initialized");
    let frame_index = Cell::new(0_u32);
    let render_step = |shell: &mut AppShell<WgpuRenderer>| -> usize {
        let index = frame_index.get();
        frame_index.set(index + 1);
        shell.update();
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
        slot
    };
    for _ in 0..warmup {
        render_step(&mut shell);
    }
    let count = frames.max(1);
    let mut times_ms = Vec::with_capacity(usize::try_from(count).expect("frames fit usize"));
    let mut last_slot = 0_usize;
    let mut last_stats = None;
    for step in 0..count {
        shell.debug_enter_app_context(|| {
            scroll.dispatch_raw_delta(SCROLL_DELTA_PT);
        });
        let start = Instant::now();
        let slot = render_step(&mut shell);
        times_ms.push(start.elapsed().as_secs_f64() * 1000.0);
        if step + 1 == count {
            last_slot = slot;
            last_stats = shell.renderer().last_frame_stats();
        }
    }
    times_ms.sort_by(f64::total_cmp);
    capture_last(&device, &queue, &swap[last_slot].0);
    ScrollSample {
        median_ms: times_ms[times_ms.len() / 2],
        stats: last_stats.expect("recorded frame stats"),
    }
}
