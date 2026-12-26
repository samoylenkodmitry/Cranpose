// Public renderer verification of direct full-scene shown-area recording:
// a full frame, a small partial update, a resize, a small partial update
// after resize, a clip-hidden update, and a removed record alongside a
// 128-item retained chunk all match a fresh whole-window draw byte for byte.

use std::time::Duration;

use cranpose_app_shell::AppShell;
use cranpose_core::{MutableState, location_key, mutableStateOf, remember};
use cranpose_render_wgpu::{FrameDamage, RenderStatsSnapshot, WgpuRenderer};
use cranpose_ui::{
    Color, GraphicsLayer, Modifier, Row, RowSpec, Size, VerticalAlignment, composable,
    widgets::{Box, BoxSpec},
};

use crate::support;

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const FRAME: Duration = Duration::from_nanos(16_666_667);
const CHUNK_ROWS: usize = 8;
const CHUNK_COLS: usize = 16;

#[derive(Clone, Copy, PartialEq, Eq)]
struct PageState {
    spot_tick: MutableState<u32>,
    chunk_clipped: MutableState<bool>,
    show_chunk_row_3: MutableState<bool>,
    show_removable: MutableState<bool>,
    hidden_offset_y: MutableState<u32>,
    hidden_tick: MutableState<u32>,
}

#[composable]
fn chunk_row(row: usize) {
    Row(
        Modifier::empty()
            .offset(0.0, row as f32 * 16.0)
            .size(Size::new(320.0, 16.0)),
        RowSpec::default(),
        move || {
            for col in 0..CHUNK_COLS {
                let r = (0.18 + row as f32 * 0.08).min(1.0);
                let g = (0.20 + col as f32 * 0.045).min(1.0);
                let b = 0.45 + ((row + col) % 4) as f32 * 0.1;
                Box(
                    Modifier::empty()
                        .size(Size::new(20.0, 14.0))
                        .padding(1.0)
                        .background(Color(r, g, b, 1.0)),
                    BoxSpec::default(),
                    || {},
                );
            }
        },
    );
}

#[composable]
fn clipped_child_box(hidden_y: MutableState<u32>, hidden_tick: MutableState<u32>) {
    // Clipped container whose child layer moves outside the clip on resize.
    Box(
        Modifier::empty()
            .offset(8.0, 220.0)
            .size(Size::new(120.0, 32.0))
            .clip_to_bounds()
            .background(Color(0.15, 0.18, 0.24, 1.0)),
        BoxSpec::default(),
        move || {
            let hy = hidden_y.get() as f32;
            let ht = hidden_tick.get();
            // Non-leaf child layer so `collect_child` handles clip
            // rejection through `record_hidden` -> `write_hidden`.
            Box(
                Modifier::empty()
                    .offset(4.0, hy)
                    .size(Size::new(40.0, 20.0))
                    .background(Color(0.3, 0.4 + 0.2 * (ht % 3) as f32, 0.85, 1.0)),
                BoxSpec::default(),
                || {
                    Box(
                        Modifier::empty()
                            .size(Size::new(10.0, 10.0))
                            .background(Color(0.9, 0.9, 0.2, 1.0)),
                        BoxSpec::default(),
                        || {},
                    );
                },
            );
        },
    );
}

#[composable]
fn direct_shown_page(state: PageState) {
    let bg = Color(0.08, 0.09, 0.12, 1.0);
    let spot = state.spot_tick;
    let chunk_clipped = state.chunk_clipped;
    let show_row_3 = state.show_chunk_row_3;
    let show_removable = state.show_removable;
    let hidden_y = state.hidden_offset_y;
    let hidden_tick = state.hidden_tick;

    Box(
        Modifier::empty().fill_max_size().background(bg),
        BoxSpec::default(),
        move || {
            // Changeable spot at the top-left.
            let t = spot.get();
            Box(
                Modifier::empty()
                    .offset(8.0, 4.0)
                    .size(Size::new(28.0, 14.0))
                    .background(Color(0.2 + 0.18 * (t % 4) as f32, 0.72, 0.32, 1.0)),
                BoxSpec::default(),
                || {},
            );

            // Removable sibling record at the top-right.
            if show_removable.get() {
                Box(
                    Modifier::empty()
                        .offset(320.0, 4.0)
                        .size(Size::new(36.0, 14.0))
                        .background(Color(0.92, 0.32, 0.24, 1.0)),
                    BoxSpec::default(),
                    || {},
                );
            }

            // 8 rows x 16 flat tiles = 128 items forming a retained chunk.
            // Toggling `GraphicsLayer::clip` on the outer 40px-tall wrapper
            // clips rows 3..7 out without moving the wrapper or mutating the
            // chunk rows' `RecordChanges`, so clearing the clip reproduces the
            // exact retained chunk key.
            Box(
                Modifier::empty()
                    .offset(0.0, 24.0)
                    .size(Size::new(340.0, 40.0))
                    .graphics_layer(move || GraphicsLayer {
                        clip: chunk_clipped.get(),
                        ..Default::default()
                    }),
                BoxSpec::default(),
                move || {
                    // Fixed-size container so removing row 3 on a partial frame
                    // leaves the container and other rows untouched.
                    Box(
                        Modifier::empty()
                            .wrap_content_height(VerticalAlignment::Top, true)
                            .offset(8.0, 0.0)
                            .size(Size::new(320.0, 132.0)),
                        BoxSpec::default(),
                        move || {
                            for row in 0..CHUNK_ROWS {
                                if row == 3 && !show_row_3.get() {
                                    continue;
                                }
                                chunk_row(row);
                            }
                            // Non-flat trailing sibling keeps the container
                            // from being chunked as a single member so the
                            // retained chunk forms directly over `row_0..row_7`.
                            Box(
                                Modifier::empty()
                                    .offset(0.0, 128.0)
                                    .size(Size::new(2.0, 2.0))
                                    .graphics_layer(|| GraphicsLayer {
                                        alpha: 0.9,
                                        ..Default::default()
                                    })
                                    .background(Color(0.2, 0.2, 0.2, 1.0)),
                                BoxSpec::default(),
                                || {},
                            );
                        },
                    );
                },
            );

            clipped_child_box(hidden_y, hidden_tick);
        },
    );
}

const TARGET_USAGES: wgpu::TextureUsages = wgpu::TextureUsages::RENDER_ATTACHMENT
    .union(wgpu::TextureUsages::COPY_SRC)
    .union(wgpu::TextureUsages::COPY_DST)
    .union(wgpu::TextureUsages::TEXTURE_BINDING);

struct DirectShownHarness {
    shell: AppShell<WgpuRenderer>,
    state: PageState,
    device: wgpu::Device,
    queue: wgpu::Queue,
    kept: (wgpu::Texture, wgpu::TextureView),
    fresh: (wgpu::Texture, wgpu::TextureView),
    width: u32,
}

impl DirectShownHarness {
    fn new(renderer: WgpuRenderer, width: u32, height: u32) -> Self {
        let device = renderer.try_device().expect("device").clone();
        let queue = renderer.try_queue_for_tests().expect("queue").clone();
        let kept = support::render_target(&device, width, height, FORMAT, TARGET_USAGES);
        let fresh = support::render_target(&device, width, height, FORMAT, TARGET_USAGES);
        let slot = std::rc::Rc::new(std::cell::Cell::new(None::<PageState>));
        let capture = std::rc::Rc::clone(&slot);
        let shell = AppShell::new_with_size_and_density(
            renderer,
            location_key(file!(), line!(), column!()),
            move || {
                let state = PageState {
                    spot_tick: remember(|| mutableStateOf(0u32)).with(|s| *s),
                    chunk_clipped: remember(|| mutableStateOf(false)).with(|s| *s),
                    show_chunk_row_3: remember(|| mutableStateOf(true)).with(|s| *s),
                    show_removable: remember(|| mutableStateOf(true)).with(|s| *s),
                    hidden_offset_y: remember(|| mutableStateOf(6u32)).with(|s| *s),
                    hidden_tick: remember(|| mutableStateOf(0u32)).with(|s| *s),
                };
                capture.set(Some(state));
                direct_shown_page(state);
            },
            (width, height),
            (width as f32, height as f32),
            1.0,
        );
        let state = slot.get().expect("page state initialized");
        Self {
            shell,
            state,
            device,
            queue,
            kept,
            fresh,
            width,
        }
    }

    fn resize(&mut self, width: u32, height: u32) {
        self.width = width;
        self.kept = support::render_target(&self.device, width, height, FORMAT, TARGET_USAGES);
        self.fresh = support::render_target(&self.device, width, height, FORMAT, TARGET_USAGES);
        self.shell.renderer().note_surface_reconfigured();
        self.shell.set_buffer_size(width, height);
        self.shell.set_viewport(width as f32, height as f32);
    }

    fn draw_and_compare(&mut self, label: &str, kept: bool) -> RenderStatsSnapshot {
        self.shell.update_after_exact_interval(FRAME);
        support::draw_settled(self.shell.renderer(), |renderer| {
            renderer.render_swapchain_image_for_tests(&self.kept.0, &self.kept.1, 0, 1, kept)
        })
        .expect("kept frame renders");
        let stats = self
            .shell
            .renderer()
            .last_frame_stats()
            .expect("frame statistics");
        let kept_pixels = support::read_texture(&self.device, &self.queue, &self.kept.0);

        support::render_drawn(self.shell.renderer(), &self.fresh.0, &self.fresh.1)
            .expect("fresh frame renders");
        let fresh_pixels = support::read_texture(&self.device, &self.queue, &self.fresh.0);
        support::assert_same_bytes(label, self.width, &kept_pixels, &fresh_pixels);
        stats
    }
}

#[test]
fn direct_shown_frames_match_fresh_across_partial_resize_and_retained_chunk() {
    let Some((_lock, renderer)) = support::headless_renderer_parts_with_display_format(FORMAT)
        .map_err(|err| eprintln!("skipping (headless WGPU init failed): {err}"))
        .ok()
    else {
        return;
    };

    let mut harness = DirectShownHarness::new(renderer, 440, 340);

    // 1. Initial full frame seeds the target and compiles the 128-item retained chunk.
    let f1 = harness.draw_and_compare("initial full frame", false);
    assert_eq!(f1.damage, FrameDamage::Full);

    // 2. Small change -> partial frame verified against fresh render.
    harness.shell.debug_enter_app_context(|| {
        harness.state.spot_tick.set(1);
    });
    let f2 = harness.draw_and_compare("small change before resize", true);
    assert!(
        matches!(f2.damage, FrameDamage::Part(_)) && f2.repainted_pixels < 440 * 340,
        "small change must repaint partially: {f2:?}"
    );

    // 3. Resize + move clipped child outside its clip box (direct unculled walk writes Hidden).
    harness.resize(400, 300);
    harness.shell.debug_enter_app_context(|| {
        harness.state.hidden_offset_y.set(80);
    });
    let f3 = harness.draw_and_compare("resize full frame", false);
    assert_eq!(f3.damage, FrameDamage::Full);

    // 4. Small change after resize -> partial frame verified against fresh render.
    harness.shell.debug_enter_app_context(|| {
        harness.state.spot_tick.set(2);
    });
    let f4 = harness.draw_and_compare("small change after resize", true);
    assert!(
        matches!(f4.damage, FrameDamage::Part(_)) && f4.repainted_pixels < 400 * 300,
        "small change after resize must repaint partially: {f4:?}"
    );

    // 5. Mutating the now clip-hidden box must not repaint pixels on screen.
    harness.shell.debug_enter_app_context(|| {
        harness.state.hidden_tick.set(1);
    });
    let f5 = harness.draw_and_compare("mutation of clip-hidden child after resize", true);
    assert_eq!(
        f5.repainted_pixels, 0,
        "mutating a child recorded as Hidden during the resize walk should not repaint: {f5:?}"
    );

    // 6. Clip the 128-item chunk to 40px tall on a direct unculled resize
    // frame so row 0 is walked directly (invalidating its prior `ShownChunks`
    // entry) while row 3 is clipped out and recorded as Hidden. Clearing the
    // clip on the next direct unculled resize reproduces the exact retained
    // chunk key; removing row 3 on the following partial frame would leave
    // ghost pixels if `ShownChunks` were not invalidated.
    harness.resize(404, 300);
    harness.shell.debug_enter_app_context(|| {
        harness.state.chunk_clipped.set(true);
    });
    let f6 = harness.draw_and_compare("unculled frame clipping retained chunk", false);
    assert_eq!(f6.damage, FrameDamage::Full);

    // One partial frame while clipped resets the consecutive full-frame counter
    // so the next resize unclips the chunk without backing off.
    harness.shell.debug_enter_app_context(|| {
        harness.state.spot_tick.set(3);
    });
    let f6b = harness.draw_and_compare("partial frame while chunk is clipped", true);
    assert!(
        matches!(f6b.damage, FrameDamage::Part(_)),
        "small change while chunk is clipped must paint partial damage: {f6b:?}"
    );

    harness.resize(400, 300);
    harness.shell.debug_enter_app_context(|| {
        harness.state.chunk_clipped.set(false);
    });
    let f7 = harness.draw_and_compare("unculled frame unclipping retained chunk", false);
    assert_eq!(f7.damage, FrameDamage::Full);

    // 7. Partial frame removing a record inside the 128-item chunk and the removable sibling.
    harness.shell.debug_enter_app_context(|| {
        harness.state.show_chunk_row_3.set(false);
        harness.state.show_removable.set(false);
    });
    let f8 = harness.draw_and_compare("partial frame removing records with retained chunk", true);
    assert!(
        matches!(f8.damage, FrameDamage::Part(_)),
        "removing a record after restoring the chunk must paint partial damage: {f8:?}"
    );
}
