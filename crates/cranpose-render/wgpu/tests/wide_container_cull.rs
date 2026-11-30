//! Partial-damage pixel-parity tests for wide containers (`>= 32` children)
//! whose unchanged children are culled in 16-item spatial chunks.

use std::{cell::RefCell, rc::Rc, sync::MutexGuard};

use cranpose_app_shell::AppShell;
use cranpose_core::{MutableState, location_key, rememberMutableStateOf};
use cranpose_render_wgpu::{FrameDamage, WgpuRenderer};
use cranpose_ui::{
    Box, BoxSpec, Color, Column, ColumnSpec, GraphicsLayer, Modifier, Row, RowSpec, composable,
};
use cranpose_ui_graphics::{Brush, Rect};

use crate::support;

const WIDTH: u32 = 320;
const HEIGHT: u32 = 240;

struct ParityRunner {
    _guard: MutexGuard<'static, ()>,
    shell: AppShell<WgpuRenderer>,
    step: Rc<RefCell<Option<MutableState<u32>>>>,
    kept: (wgpu::Texture, wgpu::TextureView),
    direct: (wgpu::Texture, wgpu::TextureView),
    drawn_once: bool,
}

impl ParityRunner {
    fn new(build: impl Fn(MutableState<u32>) + 'static) -> Option<Self> {
        let (_guard, renderer) =
            support::headless_renderer_parts_with_display_format(wgpu::TextureFormat::Rgba8Unorm)
                .ok()?;
        let device = renderer.try_device().expect("device").clone();
        let usage = wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST;
        let kept = support::render_target(
            &device,
            WIDTH,
            HEIGHT,
            wgpu::TextureFormat::Rgba8Unorm,
            usage,
        );
        let direct = support::render_target(
            &device,
            WIDTH,
            HEIGHT,
            wgpu::TextureFormat::Rgba8Unorm,
            usage,
        );
        let step: Rc<RefCell<Option<MutableState<u32>>>> = Rc::new(RefCell::new(None));
        let slot = Rc::clone(&step);
        let mut shell = AppShell::new(renderer, location_key(file!(), line!(), column!()), {
            move || {
                let state = rememberMutableStateOf(|| 0u32);
                *slot.borrow_mut() = Some(state);
                build(state);
            }
        });
        shell.set_density(1.0);
        shell.set_buffer_size(WIDTH, HEIGHT);
        shell.set_viewport(WIDTH as f32, HEIGHT as f32);
        shell.update();
        Some(Self {
            _guard,
            shell,
            step,
            kept,
            direct,
            drawn_once: false,
        })
    }

    fn verify_step(&mut self, next_step: u32, label: &str) -> FrameDamage {
        let state = self
            .step
            .borrow()
            .as_ref()
            .copied()
            .expect("step state initialized");
        self.shell.debug_enter_app_context(|| state.set(next_step));
        self.shell.update();

        let renderer = self.shell.renderer();
        let device = renderer.try_device().expect("device").clone();
        let queue = renderer.try_queue_for_tests().expect("queue").clone();

        renderer
            .render_swapchain_image_for_tests(&self.kept.0, &self.kept.1, 0, 1, self.drawn_once)
            .expect("kept frame renders");
        assert_eq!(
            renderer.device_error_count_for_tests(),
            0,
            "{label}: kept frame must produce zero GPU validation errors"
        );
        self.drawn_once = true;
        let stats = renderer.last_frame_stats().expect("kept frame stats");
        let kept_pixels = support::read_texture(&device, &queue, &self.kept.0);

        renderer
            .render(&self.direct.0, &self.direct.1, WIDTH, HEIGHT)
            .expect("direct frame renders");
        assert_eq!(
            renderer.device_error_count_for_tests(),
            0,
            "{label}: direct frame must produce zero GPU validation errors"
        );
        let direct_pixels = support::read_texture(&device, &queue, &self.direct.0);

        support::assert_bytes_within(label, WIDTH, &kept_pixels, &direct_pixels, 0);
        stats.damage
    }
}

fn tile_color(index: usize) -> Color {
    let r = u8::try_from((index * 37 + 40) % 200 + 30).expect("channel fits u8");
    let g = u8::try_from((index * 53 + 70) % 200 + 30).expect("channel fits u8");
    let b = u8::try_from((index * 71 + 90) % 200 + 30).expect("channel fits u8");
    Color::from_rgb_u8(r, g, b)
}

#[composable]
fn StillWideGrid(rows: usize, cols: usize) {
    Column(
        Modifier::empty().fill_max_size().draw_behind(|scope| {
            scope.draw_rect_at(
                Rect {
                    x: 2.0,
                    y: 2.0,
                    width: 14.0,
                    height: 14.0,
                },
                Brush::solid(Color::from_rgb_u8(240, 210, 40)),
            );
        }),
        ColumnSpec::default(),
        move || {
            for row in 0..rows {
                Row(Modifier::empty(), RowSpec::default(), move || {
                    for col in 0..cols {
                        Box(
                            Modifier::empty()
                                .size_points(6.0, 4.0)
                                .background(tile_color(row * cols + col)),
                            BoxSpec::default(),
                            || {},
                        );
                    }
                });
            }
        },
    );
}

#[composable]
fn MovingCursor(step: MutableState<u32>) {
    let positions = [
        (4.0, 4.0),
        (220.0, 180.0),
        (10.0, 120.0),
        (180.0, 24.0),
        (90.0, 200.0),
        (250.0, 80.0),
        (4.0, 4.0),
        (140.0, 140.0),
    ];
    Box(
        Modifier::empty()
            .size_points(18.0, 18.0)
            .graphics_layer(move || {
                let (tx, ty) = positions[(step.get() as usize) % positions.len()];
                GraphicsLayer {
                    translation_x: tx,
                    translation_y: ty,
                    ..Default::default()
                }
            })
            .background(Color::from_rgb_u8(255, 60, 120)),
        BoxSpec::default(),
        || {},
    );
}

#[test]
fn wide_still_grid_with_moving_cursor_matches_full_render_byte_for_byte() {
    let Some(mut runner) = ParityRunner::new(|step| {
        Box(
            Modifier::empty()
                .fill_max_size()
                .background(Color::from_rgb_u8(16, 18, 24)),
            BoxSpec::default(),
            move || {
                StillWideGrid(48, 40);
                MovingCursor(step);
            },
        );
    }) else {
        return;
    };

    for step in 0..8 {
        let damage = runner.verify_step(step, &format!("wide grid step {step}"));
        if step >= 1 {
            assert!(
                matches!(damage, FrameDamage::Part(_)),
                "steady step {step} over a wide still grid must repaint partial damage, got {damage:?}"
            );
        }
    }
}

#[test]
fn mutating_a_tile_inside_a_wide_container_invalidates_its_chunk_cache() {
    let Some(mut runner) = ParityRunner::new(|step| {
        Box(
            Modifier::empty()
                .fill_max_size()
                .background(Color::from_rgb_u8(14, 16, 20)),
            BoxSpec::default(),
            move || {
                let s = step.get();
                Column(Modifier::empty(), ColumnSpec::default(), move || {
                    for index in 0..48usize {
                        if index == 19 && s >= 4 {
                            continue;
                        }
                        let (w, h, color) = if index == 37 && s >= 3 {
                            (180.0, 6.0, Color::from_rgb_u8(255, 255, 40))
                        } else {
                            (120.0, 4.0, tile_color(index))
                        };
                        Box(
                            Modifier::empty().size_points(w, h).background(color),
                            BoxSpec::default(),
                            || {},
                        );
                    }
                });
                MovingCursor(step);
            },
        );
    }) else {
        return;
    };

    for step in 0..7 {
        let damage = runner.verify_step(step, &format!("mutating wide container step {step}"));
        if matches!(step, 1 | 2 | 6) {
            assert!(
                matches!(damage, FrameDamage::Part(_)),
                "steady step {step} must repaint partial damage, got {damage:?}"
            );
        }
    }
}

#[test]
fn moving_a_wide_container_then_holding_still_uses_new_chunk_positions() {
    let Some(mut runner) = ParityRunner::new(|step| {
        Box(
            Modifier::empty()
                .fill_max_size()
                .background(Color::from_rgb_u8(20, 22, 30)),
            BoxSpec::default(),
            move || {
                Box(
                    Modifier::empty().graphics_layer(move || {
                        let shifted = step.get() >= 3;
                        GraphicsLayer {
                            translation_x: if shifted { 40.0 } else { 0.0 },
                            translation_y: if shifted { 32.0 } else { 0.0 },
                            ..Default::default()
                        }
                    }),
                    BoxSpec::default(),
                    || {
                        StillWideGrid(48, 12);
                    },
                );
                MovingCursor(step);
            },
        );
    }) else {
        return;
    };

    for step in 0..7 {
        let damage = runner.verify_step(step, &format!("moved wide container step {step}"));
        if step >= 4 {
            assert!(
                matches!(damage, FrameDamage::Part(_)),
                "step {step} after container holds still must repaint partial damage, got {damage:?}"
            );
        }
    }
}
