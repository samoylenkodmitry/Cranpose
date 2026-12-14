// Public UI integration tests for parent-owned leaf draws: pixels, partial
// repaint, accessibility bounds and actions across label edits, row moves,
// modifier promotion/demotion, font/density changes, keyed node reuse,
// overlapping siblings and the #2059 scrolling notes workload.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use cranpose_app_shell::{
    AppShell,
    placed_semantics::{PlacedSemanticsNode, placed_semantics_from_shell},
};
use cranpose_core::{MutableState, NodeId, key, location_key, rememberMutableStateOf};
use cranpose_render_pixels::{Picture, PixelRect, PixelsRenderer};
use cranpose_ui::{
    Box, BoxSpec, Column, ColumnSpec, LazyColumn, LazyColumnSpec, LazyListScope, LazyListState,
    LinearArrangement, Modifier, Row, RowSpec, Text, TextStyle, rememberLazyListState,
};
use cranpose_ui_graphics::{Color, GraphicsLayer, Rect};

const WIDTH: u32 = 280;
const HEIGHT: u32 = 220;

fn new_shell(scale: f32, content: impl FnMut() + 'static) -> AppShell<PixelsRenderer> {
    let mut shell = AppShell::new(
        PixelsRenderer::new(),
        location_key(file!(), line!(), column!()),
        content,
    );
    shell.set_semantics_enabled(true);
    shell.set_density(scale);
    shell.set_viewport(WIDTH as f32 / scale, HEIGHT as f32 / scale);
    shell
}

fn draw_full(shell: &mut AppShell<PixelsRenderer>, scale: f32) -> Vec<u8> {
    let mut full = vec![0u8; (WIDTH * HEIGHT * 4) as usize];
    shell.primary().with_renderer(|renderer| {
        renderer.draw_scaled(&mut full, WIDTH, HEIGHT, scale);
    });
    full
}

fn first_diff(a: &[u8], b: &[u8]) -> Option<(usize, usize)> {
    let idx = a
        .as_chunks::<4>()
        .0
        .iter()
        .zip(b.as_chunks::<4>().0)
        .position(|(p, q)| p != q)?;
    Some((idx % WIDTH as usize, idx / WIDTH as usize))
}

struct PartialFrame {
    picture: Picture,
    areas: Vec<PixelRect>,
    kept: Vec<u8>,
    full: Vec<u8>,
    scratch: Vec<u8>,
}

impl PartialFrame {
    fn new() -> Self {
        let len = (WIDTH * HEIGHT * 4) as usize;
        Self {
            picture: Picture::default(),
            areas: Vec::new(),
            kept: vec![0; len],
            full: vec![0; len],
            scratch: Vec::new(),
        }
    }

    fn step(&mut self, shell: &mut AppShell<PixelsRenderer>, scale: f32, label: &str) {
        shell.primary().with_renderer(|renderer| {
            renderer.update_picture(&mut self.picture, WIDTH, HEIGHT, scale, &mut self.areas);
            for area in &self.areas {
                let row_bytes = area.width as usize * 4;
                self.scratch.resize(row_bytes * area.height as usize, 0);
                renderer.draw_picture_area(&self.picture, *area, &mut self.scratch);
                for (row, src) in self.scratch.chunks_exact(row_bytes).enumerate() {
                    let dst = ((area.y as usize + row) * WIDTH as usize + area.x as usize) * 4;
                    self.kept[dst..dst + row_bytes].copy_from_slice(src);
                }
            }
            renderer.draw_scaled(&mut self.full, WIDTH, HEIGHT, scale);
        });
        assert_eq!(
            first_diff(&self.kept, &self.full),
            None,
            "{label}: kept partial repaint differs from full redraw; areas={:?}",
            self.areas
        );
    }
}

fn semantics_summary(
    root: &PlacedSemanticsNode,
) -> Vec<(Option<String>, bool, Rect, Option<Rect>)> {
    root.flatten()
        .into_iter()
        .filter(|node| node.label.is_some() || node.clickable || node.test_tag.is_some())
        .map(|node| {
            (
                node.label.clone(),
                node.clickable,
                node.layout_bounds,
                node.touch_bounds,
            )
        })
        .collect()
}

fn tile_ui(label_text: String, accent: Color) {
    Column(
        Modifier::empty()
            .width(120.0)
            .height(44.0)
            .background(Color::from_rgb_u8(28, 34, 48))
            .padding(4.0),
        ColumnSpec::default(),
        move || {
            Text(label_text.clone(), Modifier::empty(), TextStyle::default());
            Row(
                Modifier::empty().height(16.0),
                RowSpec::default(),
                move || {
                    Box(
                        Modifier::empty().size_points(8.0, 8.0).background(accent),
                        BoxSpec::default(),
                        || {},
                    );
                    Text("ok", Modifier::empty(), TextStyle::default());
                },
            );
        },
    );
}

#[test]
fn single_changed_label_keeps_pixels_partial_repaint_and_semantics_exact() {
    let build = |initial: u32| {
        let slot: Rc<RefCell<Option<MutableState<u32>>>> = Rc::default();
        let capture = Rc::clone(&slot);
        let shell = new_shell(1.0, move || {
            let step = rememberMutableStateOf(|| initial);
            *capture.borrow_mut() = Some(step);
            Box(
                Modifier::empty().fill_max_size(),
                BoxSpec::default(),
                move || {
                    Box(
                        Modifier::empty().offset(8.0, 8.0),
                        BoxSpec::default(),
                        move || {
                            tile_ui(
                                format!("Tile {}", step.value()),
                                Color::from_rgb_u8(80, 200, 120),
                            );
                        },
                    );
                    Box(
                        Modifier::empty().offset(8.0, 160.0),
                        BoxSpec::default(),
                        || {
                            tile_ui("Distant".to_owned(), Color::from_rgb_u8(220, 90, 90));
                        },
                    );
                },
            );
        });
        (shell, slot)
    };

    let (mut shell, state) = build(0);
    let mut frame = PartialFrame::new();
    for step in 0..4u32 {
        if step > 0 {
            state.borrow().expect("state").set(step);
        }
        shell.update();
        frame.step(&mut shell, 1.0, &format!("label step {step}"));
        if step > 0 {
            assert!(
                !frame.areas.is_empty(),
                "step {step}: changing top label must report dirty area"
            );
            for area in &frame.areas {
                assert!(
                    area.y + area.height <= 156,
                    "step {step}: distant bottom tile must not be repainted; areas={:?}",
                    frame.areas
                );
            }
        }
    }

    let (mut fresh, _) = build(3);
    fresh.update();
    assert_eq!(
        first_diff(&frame.full, &draw_full(&mut fresh, 1.0)),
        None,
        "updated label frame must match fresh shell"
    );
    let updated_sem = placed_semantics_from_shell(&mut shell).expect("updated semantics");
    let fresh_sem = placed_semantics_from_shell(&mut fresh).expect("fresh semantics");
    assert_eq!(
        semantics_summary(&updated_sem),
        semantics_summary(&fresh_sem),
        "semantics bounds and labels must match fresh shell"
    );
}

#[test]
fn row_move_and_overlapping_siblings_preserve_paint_order_and_bounds() {
    let build = |initial: u32| {
        let slot: Rc<RefCell<Option<MutableState<u32>>>> = Rc::default();
        let capture = Rc::clone(&slot);
        let shell = new_shell(1.0, move || {
            let step = rememberMutableStateOf(|| initial);
            *capture.borrow_mut() = Some(step);
            let s = step.value();
            let row_y = 20.0 + (s * 24) as f32;
            Box(
                Modifier::empty().fill_max_size(),
                BoxSpec::default(),
                move || {
                    // Overlapping siblings: owned box, clipped layer, owned text, top owned box.
                    Box(
                        Modifier::empty()
                            .offset(16.0, 16.0)
                            .size_points(90.0, 60.0)
                            .background(Color::from_rgb_u8(180, 40, 40)),
                        BoxSpec::default(),
                        || {},
                    );
                    Box(
                        Modifier::empty()
                            .offset(40.0, 28.0)
                            .size_points(70.0, 46.0)
                            .clip_to_bounds()
                            .background(Color::from_rgb_u8(40, 140, 210)),
                        BoxSpec::default(),
                        move || {
                            Text(format!("Mid {s}"), Modifier::empty(), TextStyle::default());
                        },
                    );
                    Box(
                        Modifier::empty()
                            .offset(64.0, 40.0)
                            .size_points(48.0, 36.0)
                            .background(Color::from_rgba_u8(240, 200, 40, 180)),
                        BoxSpec::default(),
                        || {},
                    );
                    // Moving row carrying owned leaves.
                    Row(
                        Modifier::empty()
                            .offset(140.0, row_y)
                            .size_points(120.0, 28.0)
                            .background(Color::from_rgb_u8(45, 50, 72)),
                        RowSpec::default(),
                        move || {
                            Box(
                                Modifier::empty()
                                    .size_points(12.0, 12.0)
                                    .background(Color::from_rgb_u8(90, 220, 170)),
                                BoxSpec::default(),
                                || {},
                            );
                            Text(format!("Row {s}"), Modifier::empty(), TextStyle::default());
                        },
                    );
                },
            );
        });
        (shell, slot)
    };

    let (mut shell, state) = build(0);
    let mut frame = PartialFrame::new();
    for step in [0u32, 1, 2, 3, 1] {
        state.borrow().expect("state").set(step);
        shell.update();
        frame.step(&mut shell, 1.0, &format!("move step {step}"));

        let (mut fresh, _) = build(step);
        fresh.update();
        assert_eq!(
            first_diff(&frame.full, &draw_full(&mut fresh, 1.0)),
            None,
            "move step {step}: pixels must match fresh shell"
        );
        let updated_sem = placed_semantics_from_shell(&mut shell).expect("updated semantics");
        let fresh_sem = placed_semantics_from_shell(&mut fresh).expect("fresh semantics");
        assert_eq!(
            semantics_summary(&updated_sem),
            semantics_summary(&fresh_sem),
            "move step {step}: semantics bounds must match fresh shell"
        );
    }
}

fn assert_matches_fresh(
    frame: &PartialFrame,
    fresh: &mut AppShell<PixelsRenderer>,
    scale: f32,
    label: &str,
) {
    fresh.update();
    assert_eq!(
        first_diff(&frame.full, &draw_full(fresh, scale)),
        None,
        "{label}: pixels must match fresh shell"
    );
}

fn find_clickable(shell: &mut AppShell<PixelsRenderer>, msg: &str) -> (NodeId, Option<Rect>) {
    let sem = placed_semantics_from_shell(shell).expect("semantics");
    let node = sem.flatten().into_iter().find(|n| n.clickable).expect(msg);
    (node.node_id, node.touch_bounds)
}

fn tap_at(shell: &mut AppShell<PixelsRenderer>, x: f32, y: f32) {
    shell.pointer_pressed_at_position(x, y);
    shell.pointer_released_at_position(x, y);
    shell.update();
}

type StateSlot<T> = Rc<RefCell<Option<MutableState<T>>>>;

fn build_interactive_leaf_shell(
    initial_interactive: bool,
    counter: Rc<Cell<u32>>,
) -> (AppShell<PixelsRenderer>, StateSlot<bool>) {
    let slot: StateSlot<bool> = Rc::default();
    let capture = Rc::clone(&slot);
    let shell = new_shell(1.0, move || {
        let interactive = rememberMutableStateOf(|| initial_interactive);
        *capture.borrow_mut() = Some(interactive);
        let counter = Rc::clone(&counter);
        Box(
            Modifier::empty().fill_max_size(),
            BoxSpec::default(),
            move || {
                let active = interactive.value();
                let mut target = Modifier::empty()
                    .offset(24.0, 32.0)
                    .size_points(120.0, 36.0)
                    .background(Color::from_rgb_u8(60, 110, 210));
                if active {
                    let c = Rc::clone(&counter);
                    target = target
                        .graphics_layer(|| GraphicsLayer {
                            alpha: 0.65,
                            ..GraphicsLayer::default()
                        })
                        .clickable(move |_| c.set(c.get() + 1));
                }
                Box(target, BoxSpec::default(), || {});
                Text(
                    if active { "Active" } else { "Plain" },
                    Modifier::empty().offset(28.0, 80.0),
                    TextStyle::default(),
                );
            },
        );
    });
    (shell, slot)
}

#[test]
fn modifier_change_promotes_and_demotes_leaf_with_actions_and_pixels() {
    let clicks = Rc::new(Cell::new(0u32));
    let (mut shell, state) = build_interactive_leaf_shell(false, Rc::clone(&clicks));
    let mut frame = PartialFrame::new();

    // Start plain (parent-owned leaf).
    shell.update();
    frame.step(&mut shell, 1.0, "plain initial");
    let sem0 = placed_semantics_from_shell(&mut shell).expect("plain semantics");
    assert!(
        !sem0.flatten().iter().any(|n| n.clickable),
        "plain leaf must not expose click action"
    );

    // Promote to clickable + graphics layer.
    state.borrow().expect("state").set(true);
    shell.update();
    frame.step(&mut shell, 1.0, "promoted interactive");
    let (mut fresh_active, _) = build_interactive_leaf_shell(true, Rc::new(Cell::new(0)));
    assert_matches_fresh(&frame, &mut fresh_active, 1.0, "promoted leaf");
    let (clickable_id, touch_bounds) =
        find_clickable(&mut shell, "promoted leaf must be clickable");
    let bounds = touch_bounds.expect("promoted clickable leaf must have touch bounds");
    assert!(
        shell.accessibility_activate(clickable_id, None),
        "accessibility_activate must fire on promoted leaf"
    );
    assert_eq!(
        clicks.get(),
        1,
        "accessibility activation incremented clicks"
    );
    let (cx, cy) = (
        bounds.x + bounds.width * 0.5,
        bounds.y + bounds.height * 0.5,
    );
    tap_at(&mut shell, cx, cy);
    assert_eq!(
        clicks.get(),
        2,
        "pointer click on promoted leaf incremented clicks"
    );

    // Demote back to plain parent-owned leaf.
    state.borrow().expect("state").set(false);
    shell.update();
    frame.step(&mut shell, 1.0, "demoted plain");
    let (mut fresh_plain, _) = build_interactive_leaf_shell(false, Rc::new(Cell::new(0)));
    assert_matches_fresh(&frame, &mut fresh_plain, 1.0, "demoted leaf");
    let sem_demoted = placed_semantics_from_shell(&mut shell).expect("demoted semantics");
    assert!(
        !sem_demoted.flatten().iter().any(|n| n.clickable),
        "demoted leaf must drop click action"
    );
    tap_at(&mut shell, cx, cy);
    assert_eq!(
        clicks.get(),
        2,
        "clicking demoted leaf must not fire old handler"
    );

    // Re-promote to confirm repeatable transition.
    state.borrow().expect("state").set(true);
    shell.update();
    frame.step(&mut shell, 1.0, "re-promoted");
    let (node_again_id, _) = find_clickable(&mut shell, "re-promoted leaf must be clickable");
    assert!(shell.accessibility_activate(node_again_id, None));
    assert_eq!(clicks.get(), 3, "re-promoted leaf activation must work");
}

#[test]
fn font_scale_and_density_changes_update_owned_text_pixels_and_semantics() {
    let build = |density: f32, font_scale: f32| {
        let mut shell = new_shell(density, || {
            Column(
                Modifier::empty()
                    .fill_max_size()
                    .padding(10.0)
                    .background(Color::from_rgb_u8(20, 24, 34)),
                ColumnSpec::default(),
                || {
                    Text("Alpha Heading", Modifier::empty(), TextStyle::default());
                    Box(
                        Modifier::empty()
                            .size_points(40.0, 10.0)
                            .background(Color::from_rgb_u8(100, 180, 250)),
                        BoxSpec::default(),
                        || {},
                    );
                    Text("Beta Status 123", Modifier::empty(), TextStyle::default());
                },
            );
        });
        shell.set_density(density);
        shell.set_font_scale(font_scale);
        shell
    };

    let mut shell = build(1.0, 1.0);
    let mut frame = PartialFrame::new();
    shell.update();
    frame.step(&mut shell, 1.0, "density 1.0 font 1.0");
    let base_bounds = placed_semantics_from_shell(&mut shell)
        .expect("base semantics")
        .flatten()
        .into_iter()
        .find(|n| n.label.as_deref() == Some("Alpha Heading"))
        .expect("heading node")
        .layout_bounds;

    for (density, font_scale) in [(1.0f32, 1.5f32), (1.5, 1.5), (2.0, 1.0)] {
        shell.set_density(density);
        shell.set_viewport(WIDTH as f32 / density, HEIGHT as f32 / density);
        shell.set_font_scale(font_scale);
        shell.update();
        // Reset partial-frame cache when output scale changes (different backing scale).
        let mut step_frame = PartialFrame::new();
        step_frame.step(
            &mut shell,
            density,
            &format!("density {density} font {font_scale}"),
        );
        if (density - 1.0).abs() < f32::EPSILON && font_scale > 1.0 {
            let scaled_bounds = placed_semantics_from_shell(&mut shell)
                .expect("scaled semantics")
                .flatten()
                .into_iter()
                .find(|n| n.label.as_deref() == Some("Alpha Heading"))
                .expect("heading node")
                .layout_bounds;
            assert!(
                scaled_bounds.width > base_bounds.width
                    && scaled_bounds.height > base_bounds.height,
                "font_scale=1.5 must grow owned text bounds: base={base_bounds:?} scaled={scaled_bounds:?}"
            );
        }

        let mut fresh = build(density, font_scale);
        fresh.update();
        assert_eq!(
            first_diff(&step_frame.full, &draw_full(&mut fresh, density)),
            None,
            "density={density} font_scale={font_scale}: pixels must match fresh shell"
        );
        let updated_sem = placed_semantics_from_shell(&mut shell).expect("updated semantics");
        let fresh_sem = placed_semantics_from_shell(&mut fresh).expect("fresh semantics");
        assert_eq!(
            semantics_summary(&updated_sem),
            semantics_summary(&fresh_sem),
            "density={density} font_scale={font_scale}: semantics must match fresh shell"
        );
    }
}

#[test]
fn node_reuse_keyed_reorder_and_recycling_stay_exact() {
    let build = |initial: Vec<u32>| {
        let slot: Rc<RefCell<Option<MutableState<Vec<u32>>>>> = Rc::default();
        let capture = Rc::clone(&slot);
        let shell = new_shell(1.0, move || {
            let order = rememberMutableStateOf(|| initial.clone());
            *capture.borrow_mut() = Some(order);
            Column(
                Modifier::empty()
                    .fill_max_size()
                    .padding(8.0)
                    .background(Color::from_rgb_u8(18, 22, 30)),
                ColumnSpec::default(),
                move || {
                    for id in order.value() {
                        key(id, move || {
                            let step = u8::try_from(id % 256).expect("id modulo fits u8");
                            let r = 60u8.wrapping_add(step.wrapping_mul(29));
                            let g = 180u8.wrapping_sub(step.wrapping_mul(17));
                            Row(
                                Modifier::empty().height(26.0),
                                RowSpec::default(),
                                move || {
                                    Box(
                                        Modifier::empty()
                                            .size_points(14.0, 14.0)
                                            .background(Color::from_rgb_u8(r, g, 200)),
                                        BoxSpec::default(),
                                        || {},
                                    );
                                    Text(
                                        format!("Item {id}"),
                                        Modifier::empty(),
                                        TextStyle::default(),
                                    );
                                },
                            );
                        });
                    }
                },
            );
        });
        (shell, slot)
    };

    let sequences = [
        vec![0, 1, 2, 3, 4],
        vec![4, 1, 3, 0, 2],
        vec![0, 2, 4],
        vec![6, 0, 5, 2, 4],
        vec![2, 6, 4, 5, 0],
    ];
    let (mut shell, state) = build(sequences[0].clone());
    let mut frame = PartialFrame::new();

    for (idx, seq) in sequences.iter().enumerate() {
        if idx > 0 {
            state.borrow().expect("state").set(seq.clone());
        }
        shell.update();
        frame.step(&mut shell, 1.0, &format!("reuse step {idx}"));

        let (mut fresh, _) = build(seq.clone());
        fresh.update();
        assert_eq!(
            first_diff(&frame.full, &draw_full(&mut fresh, 1.0)),
            None,
            "reuse step {idx}: pixels must match fresh shell"
        );
        let updated_sem = placed_semantics_from_shell(&mut shell).expect("updated semantics");
        let fresh_sem = placed_semantics_from_shell(&mut fresh).expect("fresh semantics");
        assert_eq!(
            semantics_summary(&updated_sem),
            semantics_summary(&fresh_sem),
            "reuse step {idx}: semantics must match fresh shell"
        );
    }
}

fn note_strip(strip: usize, tick: usize, clicked: Rc<Cell<Option<usize>>>) {
    Box(
        Modifier::empty()
            .width(260.0)
            .height(36.0)
            .background(Color::from_rgb_u8(26, 30, 42)),
        BoxSpec::default(),
        move || {
            for note in 0..12u8 {
                let note_idx = usize::from(note);
                let highlighted = (strip + note_idx) % 12 == tick % 12;
                let x = 56.0 + f32::from(note) * 16.0;
                let y = 4.0 + ((note_idx * 7 + strip * 3) % 18) as f32;
                let fill = if highlighted {
                    Color::from_rgb_u8(255, 210, 80)
                } else {
                    Color::from_rgb_u8(80 + note * 10, 160, 230 - note * 8)
                };
                Box(
                    Modifier::empty()
                        .offset(x, y)
                        .size_points(12.0, 8.0)
                        .background(fill),
                    BoxSpec::default(),
                    || {},
                );
            }
            Text(
                format!("S{strip:02}"),
                Modifier::empty().offset(4.0, 10.0),
                TextStyle::default(),
            );
            let clicked = Rc::clone(&clicked);
            Box(
                Modifier::empty()
                    .offset(32.0, 8.0)
                    .size_points(18.0, 18.0)
                    .background(Color::from_rgb_u8(90, 90, 140))
                    .clickable(move |_| clicked.set(Some(strip))),
                BoxSpec::default(),
                || {},
            );
        },
    );
}

#[test]
fn scrolling_notes_strips_keep_pixels_partial_repaint_and_semantics_exact() {
    let list_state: Rc<RefCell<Option<LazyListState>>> = Rc::default();
    let active_step: Rc<RefCell<Option<MutableState<u32>>>> = Rc::default();
    let clicked_strip = Rc::new(Cell::new(None::<usize>));

    let list_slot = Rc::clone(&list_state);
    let step_slot = Rc::clone(&active_step);
    let clicked_slot = Rc::clone(&clicked_strip);

    let mut shell = new_shell(1.0, move || {
        let state = rememberLazyListState();
        let step = rememberMutableStateOf(|| 0u32);
        *list_slot.borrow_mut() = Some(state);
        *step_slot.borrow_mut() = Some(step);
        let clicked = Rc::clone(&clicked_slot);
        LazyColumn(
            Modifier::empty()
                .offset(8.0, 8.0)
                .size_points(264.0, 200.0)
                .background(Color::from_rgb_u8(16, 18, 26)),
            state,
            LazyColumnSpec::new().vertical_arrangement(LinearArrangement::SpacedBy(4.0)),
            move |scope| {
                let tick = step.value() as usize;
                let clicked = Rc::clone(&clicked);
                scope.items(24, move |strip| {
                    note_strip(strip, tick, Rc::clone(&clicked));
                });
            },
        );
    });

    let mut frame = PartialFrame::new();
    let deltas = [0.0f32, 17.5, 28.0, 35.25, 42.0, -19.5, 64.0, 22.75];
    for (idx, delta) in deltas.iter().enumerate() {
        if idx > 0 {
            let step = u32::try_from(idx).expect("step fits u32");
            active_step.borrow().expect("step").set(step);
            list_state
                .borrow()
                .expect("lazy state")
                .dispatch_scroll_delta(*delta);
        }
        shell.update();
        frame.step(&mut shell, 1.0, &format!("notes scroll step {idx}"));
    }

    let sem = placed_semantics_from_shell(&mut shell).expect("scrolled notes semantics");
    let visible_strip = sem
        .flatten()
        .into_iter()
        .find(|node| {
            node.clickable
                && node
                    .touch_bounds
                    .is_some_and(|b| b.y >= 8.0 && b.y + b.height <= 208.0)
        })
        .expect("a visible scrolled strip action must exist");
    assert!(
        shell.accessibility_activate(visible_strip.node_id, None),
        "activating a scrolled strip button must succeed"
    );
    assert!(
        clicked_strip.get().is_some(),
        "scrolled strip click handler must run"
    );
}
