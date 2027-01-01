// Public renderer verification that clipped card movement neither leaks damage
// across a hard rectangular clip nor grazes an adjacent still region — both
// when a card slides in from behind its clip and when it stops 2 px beside the
// still region.

use cranpose_app_shell::AppShell;
use cranpose_core::{MutableState, location_key, mutableStateOf, remember};
use cranpose_render_wgpu::{FrameDamage, RenderStatsSnapshot, WgpuRenderer};
use cranpose_ui::{
    Box, BoxSpec, Color, Column, ColumnSpec, GraphicsLayer, Modifier, ScrollState, Size, Text,
    TextStyle, composable,
};
use cranpose_ui_graphics::CompositingStrategy;

use crate::support::{
    self,
    page_pair::{
        KeptFrameMode, SWAPCHAIN_PARITY_FORMAT, SWAPCHAIN_PARITY_FRAME, SwapchainParityTargets,
    },
};

const WIDTH: u32 = 320;
const HEIGHT: u32 = 260;
const STILL_HEIGHT_DP: u32 = 100;
const STILL_HEIGHT: f32 = STILL_HEIGHT_DP as f32;
const CARD_WIDTH: f32 = 260.0;
const CARD_HEIGHT: f32 = 56.0;
const SCALES: [(f32, u32, u32); 3] = [(1.0, WIDTH, HEIGHT), (1.5, 480, 390), (2.0, 640, 520)];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum StillClip {
    Clipped,
    Unclipped,
}

#[derive(Clone, Copy, PartialEq)]
struct CardOffset {
    x: f32,
    y: f32,
}

#[composable]
fn still_region(clip: StillClip) {
    let mut modifier = Modifier::empty()
        .offset(0.0, 0.0)
        .size(Size::new(WIDTH as f32, STILL_HEIGHT));
    if clip == StillClip::Clipped {
        modifier = modifier.clip_to_bounds();
    }
    Box(modifier, BoxSpec::default(), || {
        // Bottom row of static tiles flush against the bottom edge of the still
        // region so any 2 px graze across the boundary touches live content.
        for col in 0..8 {
            let x = 4.0 + col as f32 * 39.0;
            Box(
                Modifier::empty()
                    .offset(x, STILL_HEIGHT - 12.0)
                    .size(Size::new(35.0, 12.0))
                    .rounded_corners(2.0)
                    .background(Color(0.22, 0.34 + 0.04 * (col % 4) as f32, 0.48, 1.0)),
                BoxSpec::default(),
                || {},
            );
        }
        // An isolated offscreen badge flush against the bottom edge of the
        // still region (y = 68..100): has zero blur padding beyond y = 100, yet
        // records a layer cache hit or isolated render whenever the culled walk
        // enters the still region (even if WindowCut later drops plain ops).
        Box(
            Modifier::empty()
                .offset(24.0, STILL_HEIGHT - 32.0)
                .size(Size::new(72.0, 32.0))
                .graphics_layer(|| GraphicsLayer {
                    compositing_strategy: CompositingStrategy::Offscreen,
                    ..GraphicsLayer::default()
                })
                .background(Color(0.72, 0.32, 0.24, 1.0)),
            BoxSpec::default(),
            || {},
        );
    });
}

#[composable]
fn clipped_cards_region(cards_top: f32, card_offset: MutableState<CardOffset>) {
    Box(
        Modifier::empty()
            .offset(0.0, cards_top)
            .size(Size::new(WIDTH as f32, HEIGHT as f32 - cards_top))
            .clip_to_bounds(),
        BoxSpec::default(),
        move || {
            Box(
                Modifier::empty()
                    .offset(8.0, 0.0)
                    .size(Size::new(CARD_WIDTH, CARD_HEIGHT))
                    .graphics_layer(move || {
                        let offset = card_offset.get();
                        GraphicsLayer {
                            translation_x: offset.x,
                            translation_y: offset.y,
                            ..GraphicsLayer::default()
                        }
                    })
                    .rounded_corners(4.0)
                    .background(Color(0.18, 0.46, 0.36, 1.0)),
                BoxSpec::default(),
                || {
                    Text(
                        "Moving Card",
                        Modifier::empty().offset(10.0, 12.0),
                        TextStyle::default(),
                    );
                },
            );
        },
    );
}

#[composable]
fn neighbor_page(still_clip: StillClip, cards_top: f32, card_offset: MutableState<CardOffset>) {
    Box(
        Modifier::empty()
            .fill_max_size()
            .background(Color(0.08, 0.09, 0.12, 1.0)),
        BoxSpec::default(),
        move || {
            still_region(still_clip);
            clipped_cards_region(cards_top, card_offset);
        },
    );
}

struct NeighborHarness {
    shell: AppShell<WgpuRenderer>,
    card_offset: MutableState<CardOffset>,
    targets: SwapchainParityTargets,
}

impl NeighborHarness {
    fn new(
        renderer: WgpuRenderer,
        (scale, buffer_width, buffer_height): (f32, u32, u32),
        still_clip: StillClip,
        cards_top: f32,
        initial: CardOffset,
    ) -> Self {
        let targets = SwapchainParityTargets::new(
            &renderer,
            (buffer_width, buffer_height),
            SWAPCHAIN_PARITY_FORMAT,
        );
        let slot = std::rc::Rc::new(std::cell::Cell::new(None::<MutableState<CardOffset>>));
        let capture = std::rc::Rc::clone(&slot);
        let shell = AppShell::new_with_size_and_density(
            renderer,
            location_key(file!(), line!(), column!()),
            move || {
                let card_offset = remember(|| mutableStateOf(initial)).with(|s| *s);
                capture.set(Some(card_offset));
                neighbor_page(still_clip, cards_top, card_offset);
            },
            (buffer_width, buffer_height),
            (WIDTH as f32, HEIGHT as f32),
            scale,
        );
        let card_offset = slot.get().expect("card offset state initialized");
        Self {
            shell,
            card_offset,
            targets,
        }
    }

    fn draw_and_compare(&mut self, label: &str, mode: KeptFrameMode) -> RenderStatsSnapshot {
        self.targets
            .draw_and_compare(&mut self.shell, SWAPCHAIN_PARITY_FRAME, label, mode)
    }

    fn set_card(&mut self, offset: CardOffset) {
        self.shell.debug_enter_app_context(|| {
            self.card_offset.set(offset);
        });
    }
}

fn assert_still_region_untouched(label: &str, stats: RenderStatsSnapshot, min_cards_y_px: u32) {
    let FrameDamage::Part(rects) = stats.damage else {
        panic!(
            "{label}: moving card must stay partial, got {:?}",
            stats.damage
        );
    };
    assert!(
        !rects.rects().is_empty(),
        "{label}: moving card must produce non-empty damage"
    );
    for &rect in rects.rects() {
        assert!(
            rect[1] >= min_cards_y_px,
            "{label}: damage rect {rect:?} crossed above cards clip y={min_cards_y_px}"
        );
    }
    assert_eq!(
        stats.layer_cache_hits, 0,
        "{label}: culled walk grazed the still region's isolated badge (layer_cache_hits={})",
        stats.layer_cache_hits
    );
    assert_eq!(
        stats.isolated_layer_renders, 0,
        "{label}: culled walk re-rendered the still region's isolated badge (isolated_layer_renders={})",
        stats.isolated_layer_renders
    );
}

#[test]
fn clipped_card_sliding_and_stopping_two_px_beside_still_region_does_not_graze_it() {
    let cases = [
        // Patchwork-style abutting clipped panes: card slides in from behind
        // its clip at y=100, then stops 2 px below the still region (y=102)
        // and moves beside it without grazing the still region.
        (
            StillClip::Clipped,
            STILL_HEIGHT_DP,
            CardOffset { x: 0.0, y: -44.0 },
            &[
                CardOffset { x: 0.0, y: -36.0 },
                CardOffset { x: 0.0, y: -18.0 },
                CardOffset { x: 0.0, y: -4.0 },
                CardOffset { x: 0.0, y: 2.0 },
                CardOffset { x: 16.0, y: 2.0 },
                CardOffset { x: 16.0, y: 24.0 },
                CardOffset { x: 0.0, y: 2.0 },
            ][..],
        ),
        // Unclipped still region ending at y=100, 2 px above a clipped card
        // pane starting at y=102: the card slides in and stops at y=102
        // (2 px beside the unclipped still region) with zero graze.
        (
            StillClip::Unclipped,
            STILL_HEIGHT_DP + 2,
            CardOffset { x: 0.0, y: -40.0 },
            &[
                CardOffset { x: 0.0, y: -24.0 },
                CardOffset { x: 0.0, y: -6.0 },
                CardOffset { x: 0.0, y: 0.0 },
                CardOffset { x: 16.0, y: 0.0 },
            ][..],
        ),
    ];

    for (still_clip, cards_top_dp, initial, steps) in cases {
        for (scale, buffer_width, buffer_height) in SCALES {
            let Some((_lock, renderer)) =
                support::headless_renderer_parts_with_display_format(SWAPCHAIN_PARITY_FORMAT)
                    .map_err(|err| eprintln!("skipping (headless WGPU init failed): {err}"))
                    .ok()
            else {
                return;
            };
            let cards_top = cards_top_dp as f32;
            let min_cards_y_px = cards_top_dp * buffer_height / HEIGHT;
            let mut harness = NeighborHarness::new(
                renderer,
                (scale, buffer_width, buffer_height),
                still_clip,
                cards_top,
                initial,
            );
            // Initial whole draw settles the still region's isolated badge in
            // the layer cache before partial frames begin.
            harness.draw_and_compare(
                &format!("{still_clip:?} scale {scale} initial"),
                KeptFrameMode::Fresh,
            );
            for (index, &offset) in steps.iter().enumerate() {
                harness.set_card(offset);
                let label = format!(
                    "{still_clip:?} scale {scale} step {index} offset ({}, {})",
                    offset.x, offset.y
                );
                let stats = harness.draw_and_compare(&label, KeptFrameMode::Kept);
                assert_still_region_untouched(&label, stats, min_cards_y_px);
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
struct IsoPos {
    x: f32,
    y: f32,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ClipHost {
    ScrolledBlock,
    StaticFractional,
    WrapperOverIsolated,
}

#[composable]
fn clipped_iso_card(card_top: f32, host: ClipHost, iso_pos: MutableState<IsoPos>) {
    Box(
        Modifier::empty()
            .offset(10.2, card_top)
            .size(Size::new(140.4, 100.4))
            .clip_to_bounds()
            .background(Color(0.14, 0.18, 0.24, 1.0)),
        BoxSpec::default(),
        move || match host {
            ClipHost::WrapperOverIsolated => {
                Box(
                    Modifier::empty()
                        .size(Size::new(64.0, 48.0))
                        .graphics_layer(move || {
                            let p = iso_pos.get();
                            GraphicsLayer {
                                translation_x: p.x,
                                translation_y: p.y,
                                ..GraphicsLayer::default()
                            }
                        }),
                    BoxSpec::default(),
                    || isolated_badge(None),
                );
            }
            ClipHost::ScrolledBlock | ClipHost::StaticFractional => isolated_badge(Some(iso_pos)),
        },
    );
}

#[composable]
fn isolated_badge(iso_pos: Option<MutableState<IsoPos>>) {
    let layer_modifier = Modifier::empty()
        .size(Size::new(64.0, 48.0))
        .graphics_layer(move || {
            let (tx, ty) = iso_pos.map_or((0.0, 0.0), |state| {
                let p = state.get();
                (p.x, p.y)
            });
            GraphicsLayer {
                translation_x: tx,
                translation_y: ty,
                alpha: 0.85,
                ..GraphicsLayer::default()
            }
        })
        .rounded_corners(6.0)
        .background(Color(0.95, 0.28, 0.18, 1.0));
    Box(layer_modifier, BoxSpec::default(), || {
        Text(
            "Iso",
            Modifier::empty().offset(8.0, 12.0),
            TextStyle::default(),
        );
    });
}

#[composable]
fn snapped_clipped_iso_page(
    host: ClipHost,
    scroll: ScrollState,
    card_top: f32,
    iso_pos: MutableState<IsoPos>,
) {
    Box(
        Modifier::empty()
            .fill_max_size()
            .background(Color(0.08, 0.10, 0.14, 1.0)),
        BoxSpec::default(),
        move || match host {
            ClipHost::ScrolledBlock => {
                // Scrolled container establishes a translated content context
                // whose boundary anchor snaps the whole block rigidly, shifting
                // descendant isolated-layer clips by up to +/-0.53 device px.
                Column(
                    Modifier::empty()
                        .offset(0.0, 0.0)
                        .size(Size::new(280.0, 240.0))
                        .vertical_scroll(scroll, false),
                    ColumnSpec::default(),
                    move || {
                        Box(
                            Modifier::empty().size(Size::new(280.0, 520.0)),
                            BoxSpec::default(),
                            move || clipped_iso_card(card_top, host, iso_pos),
                        );
                    },
                );
            }
            ClipHost::StaticFractional | ClipHost::WrapperOverIsolated => {
                clipped_iso_card(card_top, host, iso_pos);
            }
        },
    );
}

#[test]
fn snapped_scrolled_block_with_clipped_isolated_layer_matches_fresh_renderer() {
    let scales = [(1.0f32, 320u32, 260u32), (1.354f32, 433u32, 352u32)];
    // Cases where the scrolled block snaps -0.4 px (scroll=5.6, card_top=15.8 ->
    // clip.y=10.2, snapped clip.y=9.8 -> row 9) and +0.4 px (scroll=5.4,
    // card_top=15.8 -> clip bottom 110.8, snapped 111.2 -> row 111), plus a
    // static fractional clip at y=10.2 where the isolated child's own anchor
    // snaps by -0.4/+0.4 px.
    let scenarios = [
        (ClipHost::ScrolledBlock, 5.6f32, 15.8f32),
        (ClipHost::ScrolledBlock, 5.4f32, 15.8f32),
        (ClipHost::StaticFractional, 0.0f32, 10.2f32),
        (ClipHost::WrapperOverIsolated, 0.0f32, 10.2f32),
    ];
    let steps = [
        // Start overlapping top-left clip edge.
        IsoPos { x: -9.8, y: -9.8 },
        // Fractional 0.1..0.9 px steps across the top-left edge.
        IsoPos { x: -9.7, y: -9.6 },
        IsoPos { x: -9.5, y: -9.4 },
        IsoPos { x: -9.2, y: -9.1 },
        IsoPos { x: -8.9, y: -8.9 },
        // Move completely clear of the top-left edge so any snapped row 9 must erase.
        IsoPos { x: 36.0, y: 28.0 },
        // Move back across top-left edge from clear interior.
        IsoPos { x: -12.3, y: -12.6 },
        // Move across the bottom-right clip edge in fractional steps.
        IsoPos { x: 96.1, y: 70.2 },
        IsoPos { x: 96.4, y: 70.5 },
        IsoPos { x: 96.8, y: 70.9 },
        // Move completely clear of bottom-right edge so outer snapped row must erase.
        IsoPos { x: 18.1, y: 14.3 },
        // Enter top edge from completely outside the clip, then retreat outside.
        IsoPos { x: 12.0, y: -52.0 },
        IsoPos { x: 12.3, y: -47.7 },
        IsoPos { x: 12.7, y: -47.2 },
        IsoPos { x: 12.9, y: -54.0 },
    ];

    for (scale, buffer_width, buffer_height) in scales {
        for (host, scroll_y, card_top) in scenarios {
            let Some((_lock, renderer)) =
                support::headless_renderer_parts_with_display_format(SWAPCHAIN_PARITY_FORMAT)
                    .map_err(|err| eprintln!("skipping (headless WGPU init failed): {err}"))
                    .ok()
            else {
                return;
            };
            let targets = SwapchainParityTargets::new(
                &renderer,
                (buffer_width, buffer_height),
                SWAPCHAIN_PARITY_FORMAT,
            );
            let pos_slot = std::rc::Rc::new(std::cell::Cell::new(None::<MutableState<IsoPos>>));
            let pos_capture = std::rc::Rc::clone(&pos_slot);
            let scroll_slot = std::rc::Rc::new(std::cell::Cell::new(None::<ScrollState>));
            let scroll_capture = std::rc::Rc::clone(&scroll_slot);
            let initial = steps[0];
            let mut shell = AppShell::new_with_size_and_density(
                renderer,
                location_key(file!(), line!(), column!()),
                move || {
                    let scroll = remember(|| ScrollState::new(scroll_y)).with(|s| *s);
                    scroll_capture.set(Some(scroll));
                    let iso_pos = remember(|| mutableStateOf(initial)).with(|s| *s);
                    pos_capture.set(Some(iso_pos));
                    snapped_clipped_iso_page(host, scroll, card_top, iso_pos);
                },
                (buffer_width, buffer_height),
                (WIDTH as f32, HEIGHT as f32),
                scale,
            );
            let iso_pos = pos_slot.get().expect("iso pos state initialized");
            if scroll_y > 0.0 {
                // First draw measures max scroll so scroll_to keeps the
                // fractional offset instead of clamping to zero.
                targets.draw_and_compare(
                    &mut shell,
                    SWAPCHAIN_PARITY_FRAME,
                    &format!("{host:?} scale {scale} scroll {scroll_y} warmup"),
                    KeptFrameMode::Fresh,
                );
                let scroll = scroll_slot.get().expect("scroll state initialized");
                shell.debug_enter_app_context(|| {
                    scroll.scroll_to(scroll_y);
                });
                assert!(
                    (scroll.value() - scroll_y).abs() < 1e-3,
                    "scroll offset should stay at {scroll_y}, got {}",
                    scroll.value()
                );
            }
            targets.draw_and_compare(
                &mut shell,
                SWAPCHAIN_PARITY_FRAME,
                &format!("{host:?} scale {scale} scroll {scroll_y} initial"),
                KeptFrameMode::Fresh,
            );
            for (index, &next) in steps.iter().skip(1).enumerate() {
                shell.debug_enter_app_context(|| {
                    iso_pos.set(next);
                });
                let label = format!(
                    "{host:?} scale {scale} scroll {scroll_y} step {index} iso=({},{})",
                    next.x, next.y
                );
                targets.draw_and_compare(
                    &mut shell,
                    SWAPCHAIN_PARITY_FRAME,
                    &label,
                    KeptFrameMode::Kept,
                );
            }
        }
    }
}
