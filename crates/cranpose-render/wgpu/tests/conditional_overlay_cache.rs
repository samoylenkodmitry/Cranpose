// Checks three guarantees for conditional overlays inside a container:
// 1. Unmounting frees `NodeId`-keyed GPU rasters even below `idle_floor`.
// 2. Repeated toggle cycles stay within the process-derived `GpuMemoryBudget`.
// 3. The parent gradient prefix and untouched sibling layers stay cached.

use std::{cell::RefCell, num::NonZeroU32, rc::Rc, sync::MutexGuard, time::Duration};

use cranpose_app_shell::AppShell;
use cranpose_core::{MutableState, location_key, mutableStateOf};
use cranpose_render_wgpu::{FreshFillLimit, GpuMemoryBudget, RenderStatsSnapshot, WgpuRenderer};
use cranpose_ui_graphics::{Brush, CompositingStrategy, GraphicsLayer};

use crate::support::{
    self,
    page::{Box, BoxSpec, Color, Modifier, RenderEffect, composable, rect_modifier},
};

const FRAME: u32 = 240;
const SOURCE_KIND_SLOT: usize = 0;
const PREFIX_KIND_SLOT: usize = 3;
const EFFECT_KIND_SLOT: usize = 4;
const IME_LIMIT_BYTES: u64 = 113 * 1024 * 1024;
const IME_IDLE_FLOOR_BYTES: u64 = 48 * 1024 * 1024;

#[composable]
fn OverlayScene(show_overlay: MutableState<bool>, overlay_tint: MutableState<u32>) {
    let background = Brush::vertical_gradient(
        vec![Color(0.10, 0.14, 0.24, 1.0), Color(0.24, 0.18, 0.34, 1.0)],
        0.0,
        FRAME as f32,
    );
    Box(
        Modifier::empty()
            .size_points(FRAME as f32, FRAME as f32)
            .draw_behind(move |scope| {
                scope.draw_rect(background.clone());
            }),
        BoxSpec::default(),
        move || {
            Box(
                rect_modifier([16.0, 16.0, 96.0, 96.0])
                    .background(Color(0.20, 0.55, 0.85, 1.0))
                    .graphics_layer(|| GraphicsLayer {
                        compositing_strategy: CompositingStrategy::Offscreen,
                        render_effect: Some(RenderEffect::blur(4.0)),
                        ..GraphicsLayer::default()
                    }),
                BoxSpec::default(),
                || {
                    Box(
                        rect_modifier([12.0, 12.0, 48.0, 48.0])
                            .background(Color(0.95, 0.80, 0.25, 1.0)),
                        BoxSpec::default(),
                        || {},
                    );
                },
            );
            Box(
                rect_modifier([16.0, 128.0, 96.0, 96.0])
                    .graphics_layer(|| GraphicsLayer {
                        compositing_strategy: CompositingStrategy::Offscreen,
                        render_effect: Some(RenderEffect::blur(4.0)),
                        ..GraphicsLayer::default()
                    })
                    .background(Color(0.25, 0.70, 0.55, 1.0)),
                BoxSpec::default(),
                || {
                    Box(
                        rect_modifier([12.0, 12.0, 48.0, 48.0])
                            .background(Color(0.95, 0.45, 0.30, 1.0)),
                        BoxSpec::default(),
                        || {},
                    );
                },
            );
            if show_overlay.get() {
                let shade = 0.25 + ((overlay_tint.get() % 5) as f32) * 0.12;
                Box(
                    rect_modifier([120.0, 24.0, 104.0, 104.0])
                        .background(Color(shade, 0.30, 0.65, 1.0))
                        .graphics_layer(|| GraphicsLayer {
                            compositing_strategy: CompositingStrategy::Offscreen,
                            render_effect: Some(RenderEffect::blur(4.0)),
                            ..GraphicsLayer::default()
                        }),
                    BoxSpec::default(),
                    || {
                        Box(
                            rect_modifier([16.0, 16.0, 52.0, 52.0])
                                .background(Color(0.90, 0.95, 0.98, 1.0)),
                            BoxSpec::default(),
                            || {},
                        );
                    },
                );
            }
        },
    );
}

type OverlayStateSlot = Rc<RefCell<Option<(MutableState<bool>, MutableState<u32>)>>>;

struct Page {
    shell: AppShell<WgpuRenderer>,
    show_overlay: MutableState<bool>,
    overlay_tint: MutableState<u32>,
}

impl Page {
    fn open(budget: GpuMemoryBudget) -> Option<(MutexGuard<'static, ()>, Self)> {
        let (lock, mut renderer) = match support::headless_renderer_parts() {
            Ok(parts) => parts,
            Err(err) => {
                eprintln!("skipping (headless WGPU init failed): {err}");
                return None;
            }
        };
        let limit = FreshFillLimit {
            fills: NonZeroU32::new(128).expect("non-zero fresh fill limit"),
            span: Duration::from_millis(200),
            idle_bytes: IME_IDLE_FLOOR_BYTES,
        };
        renderer.set_memory_budget(budget);
        renderer.set_fresh_fill_limit(Some(limit));
        let state_slot: OverlayStateSlot = Rc::new(RefCell::new(None));
        let writer = Rc::clone(&state_slot);
        let mut shell = AppShell::new(renderer, location_key(file!(), line!(), column!()), {
            move || {
                let show_overlay =
                    cranpose_core::remember(|| mutableStateOf(false)).with(|state| *state);
                let overlay_tint =
                    cranpose_core::remember(|| mutableStateOf(0u32)).with(|state| *state);
                *writer.borrow_mut() = Some((show_overlay, overlay_tint));
                OverlayScene(show_overlay, overlay_tint);
            }
        });
        shell.set_viewport(FRAME as f32, FRAME as f32);
        shell.set_buffer_size(FRAME, FRAME);
        shell.update();
        let (show_overlay, overlay_tint) = (*state_slot.borrow()).expect("scene remembers state");
        Some((
            lock,
            Self {
                shell,
                show_overlay,
                overlay_tint,
            },
        ))
    }

    fn frame(&mut self) -> RenderStatsSnapshot {
        self.shell.update();
        self.shell
            .renderer()
            .capture_frame(FRAME, FRAME)
            .expect("frame draws");
        self.shell
            .renderer()
            .last_frame_stats()
            .expect("frame stats recorded")
    }
}

#[test]
fn unmounted_overlay_releases_cached_rasters_below_idle_floor() {
    let budget = GpuMemoryBudget::from_process_limit(IME_LIMIT_BYTES);
    assert!(
        budget.bytes() < 24 * 1024 * 1024,
        "113 MiB extension limit must stay well below 96 MiB ceiling (got {} bytes)",
        budget.bytes()
    );
    let Some((_lock, mut page)) = Page::open(budget) else {
        return;
    };
    let mut baseline = page.frame();
    for _ in 0..4 {
        baseline = page.frame();
    }
    assert!(
        baseline.layer_cache_bytes < IME_IDLE_FLOOR_BYTES,
        "baseline cache bytes ({}) should sit below the 48 MiB nominal idle floor",
        baseline.layer_cache_bytes
    );

    page.show_overlay.set(true);
    let mut mounted = page.frame();
    for _ in 0..4 {
        mounted = page.frame();
    }
    assert!(
        mounted.layer_cache_bytes > baseline.layer_cache_bytes,
        "mounted blurred overlay should populate layer cache (baseline {}, mounted {})",
        baseline.layer_cache_bytes,
        mounted.layer_cache_bytes
    );

    page.show_overlay.set(false);
    let after_unmount = page.frame();
    assert_eq!(
        after_unmount.layer_cache_bytes, baseline.layer_cache_bytes,
        "unmounting the conditional overlay must release its NodeId-keyed rasters on the next frame"
    );
}

#[test]
fn conditional_overlay_toggles_stay_within_budget() {
    let budget = GpuMemoryBudget::new(256 * 1024);
    let Some((_lock, mut page)) = Page::open(budget) else {
        return;
    };
    for cycle in 0u32..8 {
        page.overlay_tint.set(cycle);
        page.show_overlay.set(true);
        for _ in 0..3 {
            let stats = page.frame();
            assert!(
                stats.layer_cache_bytes <= budget.bytes(),
                "cycle {cycle} mounted cache {} exceeded budget {}",
                stats.layer_cache_bytes,
                budget.bytes()
            );
        }
        page.show_overlay.set(false);
        let stats = page.frame();
        assert!(
            stats.layer_cache_bytes <= budget.bytes(),
            "cycle {cycle} unmounted cache {} exceeded budget {}",
            stats.layer_cache_bytes,
            budget.bytes()
        );
    }
}

#[test]
fn bare_if_overlay_toggle_keeps_gradient_prefix_and_sibling_cached() {
    let budget = GpuMemoryBudget::from_process_limit(IME_LIMIT_BYTES);
    let Some((_lock, mut page)) = Page::open(budget) else {
        return;
    };
    let mut warmed = page.frame();
    for _ in 0..5 {
        warmed = page.frame();
    }
    assert!(
        warmed.layer_cache_hits_by_kind[PREFIX_KIND_SLOT] > 0,
        "gradient prefix snapshot should hit after warmup: {warmed:?}"
    );
    assert!(
        warmed.layer_cache_hits > warmed.layer_cache_hits_by_kind[PREFIX_KIND_SLOT],
        "untouched offscreen sibling should hit after warmup: {warmed:?}"
    );

    for cycle in 0u32..4 {
        page.show_overlay.set(true);
        let shown = page.frame();
        assert_eq!(
            shown.layer_cache_misses_by_kind[PREFIX_KIND_SLOT], 0,
            "cycle {cycle}: mounting a bare if-overlay missed the gradient prefix: {shown:?}"
        );
        assert!(
            shown.layer_cache_hits_by_kind[PREFIX_KIND_SLOT] > 0,
            "cycle {cycle}: mounting a bare if-overlay did not reuse the gradient prefix: {shown:?}"
        );
        assert!(
            shown.layer_cache_hits_by_kind[SOURCE_KIND_SLOT] >= 2
                && shown.layer_cache_hits_by_kind[EFFECT_KIND_SLOT] >= 2,
            "cycle {cycle}: mounting a bare if-overlay evicted a sibling raster: {shown:?}"
        );

        page.show_overlay.set(false);
        let hidden = page.frame();
        assert_eq!(
            hidden.layer_cache_misses_by_kind[PREFIX_KIND_SLOT], 0,
            "cycle {cycle}: unmounting a bare if-overlay missed the gradient prefix: {hidden:?}"
        );
        assert!(
            hidden.layer_cache_hits_by_kind[PREFIX_KIND_SLOT] > 0,
            "cycle {cycle}: unmounting a bare if-overlay did not reuse the gradient prefix: {hidden:?}"
        );
        assert!(
            hidden.layer_cache_hits_by_kind[SOURCE_KIND_SLOT] >= 2
                && hidden.layer_cache_hits_by_kind[EFFECT_KIND_SLOT] >= 2,
            "cycle {cycle}: unmounting a bare if-overlay missed a sibling raster: {hidden:?}"
        );
        assert_eq!(
            hidden.layer_cache_misses, 0,
            "cycle {cycle}: unmounting a bare if-overlay caused cache misses: {hidden:?}"
        );
        assert_eq!(
            hidden.layer_cache_bytes, warmed.layer_cache_bytes,
            "cycle {cycle}: unmounting a bare if-overlay leaked cached bytes: {hidden:?}"
        );
    }
}
