// Public-API tests for packed modifier chains at their inline limits, joining,
// element order, steady-frame invalidation, single-argument updates, shared
// elements in the middle, and inspector metadata.

use std::{cell::Cell, rc::Rc};

use cranpose_macros::composable;
use cranpose_ui::{
    Box, BoxSpec, Color, EdgeInsets, LayoutBox, LayoutNode, LayoutTree, Modifier, Row, RowSpec,
    Size, Text, TextStyle, collect_slices_from_modifier,
};

use crate::{directional_layout::tagged, text_measured_layout_integration::layout_composition};

const VIEWPORT: Size = Size {
    width: 240.0,
    height: 160.0,
};

const RED: Color = Color(1.0, 0.0, 0.0, 1.0);
const BLUE: Color = Color(0.0, 0.0, 1.0, 1.0);
const GREEN: Color = Color(0.0, 0.7, 0.2, 1.0);

fn subject_box(layout: &LayoutTree) -> &LayoutBox {
    &tagged(layout.root(), "wrapper").children[0]
}

fn rect(node: &LayoutBox) -> (f32, f32, f32, f32) {
    (node.rect.x, node.rect.y, node.rect.width, node.rect.height)
}

#[test]
fn chains_at_four_and_five_ops_and_seven_and_eight_words_lay_out_and_draw_identically() {
    // 4 ops, 7 words (fits inline): weight(1) + background(4) + corner(1) + padding(1).
    let four_ops_seven_words = Modifier::empty()
        .weight(1.0)
        .background(RED)
        .rounded_corners(8.0)
        .padding(4.0);
    assert_eq!(
        four_ops_seven_words.padding_values(),
        EdgeInsets::uniform(4.0)
    );
    assert_eq!(four_ops_seven_words.draw_commands().len(), 1);

    // 5 ops, 3 words (overflows op limit).
    let five_ops = Modifier::empty()
        .padding(2.0)
        .padding(3.0)
        .rounded_corners(4.0)
        .clip_to_bounds()
        .fill_max_width();
    assert_eq!(five_ops.padding_values(), EdgeInsets::uniform(5.0));
    assert!(five_ops.clips_to_bounds());

    // 3 ops, 7 words (fits word limit): exact size(2) + background(4) + corner(1).
    let seven_words = Modifier::empty()
        .size_points(48.0, 24.0)
        .background(BLUE)
        .rounded_corners(6.0);
    assert_eq!(
        seven_words.explicit_size(),
        Some(Size {
            width: 48.0,
            height: 24.0,
        })
    );
    assert_eq!(seven_words.draw_commands().len(), 1);

    // 3 ops, 8 words (overflows word limit): exact size(2) + background(4) + symmetric padding(2).
    let eight_words = Modifier::empty()
        .size_points(48.0, 24.0)
        .background(BLUE)
        .padding_symmetric(6.0, 4.0);
    assert_eq!(
        eight_words.explicit_size(),
        Some(Size {
            width: 48.0,
            height: 24.0,
        })
    );
    assert_eq!(
        eight_words.padding_values(),
        EdgeInsets::symmetric(6.0, 4.0)
    );
    assert_eq!(eight_words.draw_commands().len(), 1);

    // Verify all four lay out inside a composition.
    let mut comp = cranpose_ui::run_test_composition(move || {
        Row(
            Modifier::empty()
                .size_points(200.0, 80.0)
                .content_description("row"),
            RowSpec::default(),
            move || {
                Box(
                    Modifier::empty()
                        .weight(1.0)
                        .background(RED)
                        .rounded_corners(8.0)
                        .padding(4.0),
                    BoxSpec::default(),
                    || {},
                );
                Box(
                    Modifier::empty()
                        .size_points(48.0, 24.0)
                        .background(BLUE)
                        .rounded_corners(6.0),
                    BoxSpec::default(),
                    || {},
                );
                Box(
                    Modifier::empty()
                        .size_points(48.0, 24.0)
                        .background(BLUE)
                        .padding_symmetric(6.0, 4.0),
                    BoxSpec::default(),
                    || {},
                );
            },
        );
    });
    let layout = layout_composition(&mut comp, VIEWPORT);
    let row = tagged(layout.root(), "row");
    assert_eq!(row.children.len(), 3);
    assert_eq!(row.children[1].rect.width, 48.0);
    assert_eq!(row.children[1].rect.height, 24.0);
    assert_eq!(row.children[2].rect.width, 48.0);
    assert_eq!(row.children[2].rect.height, 24.0);
    // Weighted child receives remaining width: 200 - 48 - 48 = 104.
    assert_eq!(row.children[0].rect.width, 104.0);
}

#[test]
fn then_of_two_packed_values_matches_chained_builders_when_fitting_and_overflowing() {
    // Fits packed: 2 ops (3w) + 1 op (4w) = 3 ops (7w).
    let left = Modifier::empty().padding(4.0).size_points(40.0, 20.0);
    let right = Modifier::empty().background(RED);
    let joined_fit = left.then(right);
    let chained_fit = Modifier::empty()
        .padding(4.0)
        .size_points(40.0, 20.0)
        .background(RED);
    assert_eq!(joined_fit, chained_fit);
    assert_eq!(joined_fit.padding_values(), EdgeInsets::uniform(4.0));
    assert_eq!(joined_fit.draw_commands().len(), 1);

    // Overflows word limit: 4w + 4w = 8w.
    let joined_word_overflow = Modifier::empty()
        .background(RED)
        .then(Modifier::empty().background(BLUE));
    let chained_word_overflow = Modifier::empty().background(RED).background(BLUE);
    assert_eq!(joined_word_overflow, chained_word_overflow);
    assert_eq!(joined_word_overflow.draw_commands().len(), 2);

    // Overflows op limit: 3 ops + 2 ops = 5 ops.
    let joined_op_overflow = Modifier::empty()
        .padding(1.0)
        .padding(2.0)
        .clip_to_bounds()
        .then(Modifier::empty().padding(3.0).rounded_corners(5.0));
    let chained_op_overflow = Modifier::empty()
        .padding(1.0)
        .padding(2.0)
        .clip_to_bounds()
        .padding(3.0)
        .rounded_corners(5.0);
    assert_eq!(joined_op_overflow, chained_op_overflow);
    assert_eq!(
        joined_op_overflow.padding_values(),
        EdgeInsets::uniform(6.0)
    );
    assert!(joined_op_overflow.clips_to_bounds());
}

#[test]
fn padding_and_background_order_is_preserved_in_equality_and_layout() {
    let pad_then_bg = Modifier::empty()
        .padding(10.0)
        .background(RED)
        .size_points(40.0, 20.0);
    let bg_then_pad = Modifier::empty()
        .background(RED)
        .padding(10.0)
        .size_points(40.0, 20.0);
    assert_ne!(pad_then_bg, bg_then_pad);

    let mut comp_pad_first = cranpose_ui::run_test_composition(move || {
        Box(
            Modifier::empty().content_description("wrapper"),
            BoxSpec::default(),
            move || {
                Box(
                    Modifier::empty()
                        .padding(10.0)
                        .background(RED)
                        .size_points(40.0, 20.0),
                    BoxSpec::default(),
                    || {},
                );
            },
        );
    });
    let mut comp_bg_first = cranpose_ui::run_test_composition(move || {
        Box(
            Modifier::empty().content_description("wrapper"),
            BoxSpec::default(),
            move || {
                Box(
                    Modifier::empty()
                        .background(RED)
                        .padding(10.0)
                        .size_points(40.0, 20.0),
                    BoxSpec::default(),
                    || {},
                );
            },
        );
    });
    let pad_first = layout_composition(&mut comp_pad_first, VIEWPORT);
    let bg_first = layout_composition(&mut comp_bg_first, VIEWPORT);
    // Both measure to 40 + 20 = 60 by 20 + 20 = 40 outer bounds,
    // while `padding.background` keeps padding before background and `background.padding` keeps background first.
    assert_eq!(rect(subject_box(&pad_first)), (0.0, 0.0, 60.0, 40.0));
    assert_eq!(rect(subject_box(&bg_first)), (0.0, 0.0, 60.0, 40.0));
    let pad_first_held = comp_pad_first
        .applier_mut()
        .with_node::<LayoutNode, _>(subject_box(&pad_first).node_id, |node| node.modifier())
        .expect("subject layout node");
    let bg_first_held = comp_bg_first
        .applier_mut()
        .with_node::<LayoutNode, _>(subject_box(&bg_first).node_id, |node| node.modifier())
        .expect("subject layout node");
    assert_eq!(pad_first_held, pad_then_bg);
    assert_eq!(bg_first_held, bg_then_pad);
    assert_ne!(pad_first_held, bg_first_held);
    let pad_desc = pad_first_held.to_string();
    let bg_desc = bg_first_held.to_string();
    assert!(
        pad_desc.find("padding").expect("padding in display")
            < pad_desc.find("background").expect("background in display"),
        "expected padding before background: {pad_desc}"
    );
    assert!(
        bg_desc.find("background").expect("background in display")
            < bg_desc.find("padding").expect("padding in display"),
        "expected background before padding: {bg_desc}"
    );
    // Also verify padding vs size order changes measured outer bounds.
    let mut comp_size_first = cranpose_ui::run_test_composition(|| {
        Box(
            Modifier::empty().content_description("wrapper"),
            BoxSpec::default(),
            || {
                Box(
                    Modifier::empty().size_points(40.0, 20.0).padding(10.0),
                    BoxSpec::default(),
                    || {},
                );
            },
        );
    });
    let size_first = layout_composition(&mut comp_size_first, VIEWPORT);
    assert_eq!(rect(subject_box(&size_first)), (0.0, 0.0, 40.0, 20.0));
}

#[test]
fn equal_packed_chain_across_runs_causes_no_invalidation() {
    let pass_slot = Rc::new(Cell::new(None));
    let slot = Rc::clone(&pass_slot);
    let mut composition = cranpose_ui::run_test_composition(move || {
        let pass = cranpose_core::rememberMutableStateOf(|| 0_usize);
        slot.set(Some(pass));
        Box(
            Modifier::empty().content_description("wrapper"),
            BoxSpec::default(),
            move || {
                let _: usize = pass.get();
                // Built fresh on every run with 4 ops / 7 words.
                let fresh = Modifier::empty()
                    .padding(4.0)
                    .background(RED)
                    .rounded_corners(6.0)
                    .clip_to_bounds();
                Box(fresh, BoxSpec::default(), || {
                    Text("still", Modifier::empty(), TextStyle::default());
                });
            },
        );
    });
    let layout = layout_composition(&mut composition, VIEWPORT);
    let id = subject_box(&layout).node_id;
    composition
        .applier_mut()
        .with_node::<LayoutNode, _>(id, |node| {
            node.clear_needs_redraw();
        })
        .expect("subject layout node");

    let pass = pass_slot.get().expect("pass state");
    pass.set(1);
    while composition.process_invalid_scopes().expect("recompose") {}

    let (needs_measure, needs_redraw) = composition
        .applier_mut()
        .with_node::<LayoutNode, _>(id, |node| (node.needs_measure(), node.needs_redraw()))
        .expect("subject layout node");
    assert!(
        !needs_measure,
        "equal packed chain must not invalidate measure"
    );
    assert!(
        !needs_redraw,
        "equal packed chain must not invalidate redraw"
    );
}

#[test]
fn changing_one_argument_in_packed_chain_updates_only_its_node() {
    let color_slot = Rc::new(Cell::new(None));
    let pad_slot = Rc::new(Cell::new(None));
    let c_slot = Rc::clone(&color_slot);
    let p_slot = Rc::clone(&pad_slot);
    let mut composition = cranpose_ui::run_test_composition(move || {
        let color = cranpose_core::rememberMutableStateOf(|| RED);
        let pad = cranpose_core::rememberMutableStateOf(|| 4.0_f32);
        c_slot.set(Some(color));
        p_slot.set(Some(pad));
        Box(
            Modifier::empty().content_description("wrapper"),
            BoxSpec::default(),
            move || {
                Box(
                    Modifier::empty()
                        .padding(pad.get())
                        .size_points(40.0, 20.0)
                        .background(color.get()),
                    BoxSpec::default(),
                    || {},
                );
            },
        );
    });
    let layout = layout_composition(&mut composition, VIEWPORT);
    let id = subject_box(&layout).node_id;
    assert_eq!(rect(subject_box(&layout)), (0.0, 0.0, 48.0, 28.0));
    composition
        .applier_mut()
        .with_node::<LayoutNode, _>(id, |node| node.clear_needs_redraw())
        .expect("subject layout node");

    // Draw-only change: update only background color -> redraw, no measure.
    let color = color_slot.get().expect("color state");
    color.set(BLUE);
    while composition.process_invalid_scopes().expect("recompose") {}
    let (needs_measure, needs_redraw, held) = composition
        .applier_mut()
        .with_node::<LayoutNode, _>(id, |node| {
            (node.needs_measure(), node.needs_redraw(), node.modifier())
        })
        .expect("subject layout node");
    assert!(
        !needs_measure,
        "background-only change must not invalidate measure"
    );
    assert!(needs_redraw, "background change must invalidate redraw");
    assert_eq!(
        held,
        Modifier::empty()
            .padding(4.0)
            .size_points(40.0, 20.0)
            .background(BLUE)
    );

    // Layout change: update only padding -> measure updates to 40 + 20 = 60, 20 + 20 = 40.
    let pad = pad_slot.get().expect("pad state");
    pad.set(10.0);
    while composition.process_invalid_scopes().expect("recompose") {}
    let needs_measure = composition
        .applier_mut()
        .with_node::<LayoutNode, _>(id, |node| node.needs_measure())
        .expect("subject layout node");
    assert!(needs_measure, "padding change must invalidate measure");
    let layout_after = layout_composition(&mut composition, VIEWPORT);
    assert_eq!(rect(subject_box(&layout_after)), (0.0, 0.0, 60.0, 40.0));
}

#[test]
fn chain_with_shared_element_in_the_middle_preserves_order_and_behavior() {
    let clicked = Rc::new(Cell::new(0_usize));
    let count = Rc::clone(&clicked);
    let modifier = Modifier::empty()
        .padding(6.0)
        .clickable(move |_| count.set(count.get() + 1))
        .background(GREEN)
        .rounded_corners(5.0);

    assert_eq!(modifier.padding_values(), EdgeInsets::uniform(6.0));
    let slices = collect_slices_from_modifier(&modifier);
    assert!(
        slices
            .draw_commands()
            .iter()
            .any(|cmd| matches!(cmd, cranpose_ui::DrawCommand::Background(_))),
        "background after shared clickable element must remain in draw slices"
    );
    assert!(!slices.pointer_inputs().is_empty());

    let mut comp = cranpose_ui::run_test_composition(move || {
        let count = Rc::clone(&clicked);
        Box(
            Modifier::empty().content_description("wrapper"),
            BoxSpec::default(),
            move || {
                let count = Rc::clone(&count);
                Box(
                    Modifier::empty()
                        .padding(6.0)
                        .clickable(move |_| count.set(count.get() + 1))
                        .background(GREEN)
                        .rounded_corners(5.0)
                        .size_points(50.0, 30.0),
                    BoxSpec::default(),
                    || {},
                );
            },
        );
    });
    let layout = layout_composition(&mut comp, VIEWPORT);
    assert_eq!(rect(subject_box(&layout)), (0.0, 0.0, 62.0, 42.0));
}

#[composable]
fn constant_packed_chain_box() {
    Box(
        Modifier::empty().content_description("wrapper"),
        BoxSpec::default(),
        || {
            Box(
                Modifier::empty()
                    .padding(6.0)
                    .size_points(44.0, 22.0)
                    .background(RED),
                BoxSpec::default(),
                || {},
            );
        },
    );
}

#[test]
fn composable_constant_packed_chain_lays_out_and_matches_builder() {
    let mut comp = cranpose_ui::run_test_composition(|| {
        constant_packed_chain_box();
    });
    let layout = layout_composition(&mut comp, VIEWPORT);
    let subject = subject_box(&layout);
    assert_eq!(rect(subject), (0.0, 0.0, 56.0, 34.0));
    let held = comp
        .applier_mut()
        .with_node::<LayoutNode, _>(subject.node_id, |node| node.modifier())
        .expect("subject layout node");
    assert_eq!(
        held,
        Modifier::empty()
            .padding(6.0)
            .size_points(44.0, 22.0)
            .background(RED)
    );
    #[cfg(feature = "inspection")]
    {
        let names: Vec<&str> = held
            .collect_inspector_records()
            .iter()
            .map(|r| r.name)
            .collect();
        assert_eq!(names, vec!["padding", "size", "background"]);
    }
}

#[cfg(feature = "inspection")]
#[test]
fn inspector_records_all_elements_of_packed_joined_and_overflow_chains() {
    let packed = Modifier::empty()
        .padding(4.0)
        .size_points(40.0, 20.0)
        .background(RED);
    let names: Vec<&str> = packed
        .collect_inspector_records()
        .iter()
        .map(|r| r.name)
        .collect();
    assert_eq!(names, vec!["padding", "size", "background"]);

    let joined = Modifier::empty()
        .padding(2.0)
        .then(Modifier::empty().background(BLUE).clip_to_bounds());
    let joined_names: Vec<&str> = joined
        .collect_inspector_records()
        .iter()
        .map(|r| r.name)
        .collect();
    assert_eq!(joined_names, vec!["padding", "background", "clipToBounds"]);

    let overflow = Modifier::empty()
        .padding(1.0)
        .padding(2.0)
        .background(RED)
        .clip_to_bounds()
        .fill_max_width();
    let overflow_names: Vec<&str> = overflow
        .collect_inspector_records()
        .iter()
        .map(|r| r.name)
        .collect();
    assert_eq!(
        overflow_names,
        vec![
            "padding",
            "padding",
            "background",
            "clipToBounds",
            "fillMaxWidth"
        ]
    );
}

#[test]
fn packed_chain_transitions_between_plain_and_stateful_modifiers_preserve_layout_and_draw() {
    let phase_slot = Rc::new(Cell::new(None));
    let slot = Rc::clone(&phase_slot);
    let tile = Modifier::empty()
        .size_points(40.0, 20.0)
        .background(RED)
        .rounded_corners(4.0)
        .padding(3.0);
    let recolored = Modifier::empty()
        .size_points(40.0, 20.0)
        .background(BLUE)
        .rounded_corners(4.0)
        .padding(3.0);
    let tile_for_compose = tile.clone();
    let recolored_for_compose = recolored.clone();

    let mut composition = cranpose_ui::run_test_composition(move || {
        let phase = cranpose_core::rememberMutableStateOf(|| 0_u8);
        slot.set(Some(phase));
        let tile = tile_for_compose.clone();
        let recolored = recolored_for_compose.clone();
        Box(
            Modifier::empty().content_description("wrapper"),
            BoxSpec::default(),
            move || {
                let modifier = match phase.get() {
                    0 => tile.clone(),
                    1 => recolored.clone(),
                    2 => recolored.clone().clickable(|_| {}),
                    _ => tile.clone(),
                };
                Box(modifier, BoxSpec::default(), || {});
            },
        );
    });

    let layout = layout_composition(&mut composition, VIEWPORT);
    let subject = subject_box(&layout);
    let id = subject.node_id;
    assert_eq!(
        rect(subject),
        (0.0, 0.0, 40.0, 20.0),
        "initial packed tile size"
    );

    let phase = phase_slot.get().expect("phase state");
    let mut step = |next_phase: u8| {
        composition
            .applier_mut()
            .with_node::<LayoutNode, _>(id, |node| {
                node.clear_needs_redraw();
            })
            .expect("subject layout node");
        phase.set(next_phase);
        while composition.process_invalid_scopes().expect("recompose") {}
        let flags = composition
            .applier_mut()
            .with_node::<LayoutNode, _>(id, |node| {
                (node.needs_measure(), node.needs_redraw(), node.modifier())
            })
            .expect("subject layout node");
        let after = layout_composition(&mut composition, VIEWPORT);
        (flags, rect(subject_box(&after)))
    };

    let ((needs_measure, needs_redraw, held), bounds) = step(1);
    assert!(
        !needs_measure,
        "recoloring a packed chain must not invalidate measure"
    );
    assert!(needs_redraw, "recoloring a packed chain invalidates redraw");
    assert_eq!(held, recolored, "recolored packed chain matches modifier");
    assert_eq!(
        bounds,
        (0.0, 0.0, 40.0, 20.0),
        "recolored packed tile keeps bounds"
    );

    let ((_, _, _), bounds) = step(2);
    assert_eq!(
        bounds,
        (0.0, 0.0, 40.0, 20.0),
        "stateful transition preserves bounds"
    );

    let ((_, needs_redraw, held), bounds) = step(3);
    assert!(
        needs_redraw,
        "returning to the original tile invalidates redraw"
    );
    assert_eq!(
        held, tile,
        "returning from stateful to packed restores original modifier"
    );
    assert_eq!(
        bounds,
        (0.0, 0.0, 40.0, 20.0),
        "restored packed tile keeps bounds"
    );
}

#[test]
fn text_with_symmetric_and_asymmetric_padding_preserves_content_rect_and_background() {
    let text_slot = Rc::new(Cell::new(None));
    let slot = Rc::clone(&text_slot);
    let mut composition = cranpose_ui::run_test_composition(move || {
        let label = cranpose_core::rememberMutableStateOf(|| "Tag");
        slot.set(Some(label));
        Box(
            Modifier::empty().content_description("wrapper"),
            BoxSpec::default(),
            move || {
                Text(
                    label.get(),
                    Modifier::empty()
                        .background(RED)
                        .rounded_corners(14.0)
                        .padding_symmetric(12.0, 6.0),
                    TextStyle::default(),
                );
            },
        );
    });

    let layout = layout_composition(&mut composition, VIEWPORT);
    let chip = subject_box(&layout);
    let id = chip.node_id;
    let size = Size {
        width: chip.rect.width,
        height: chip.rect.height,
    };
    let (content, draw_len, content_rect) = composition
        .applier_mut()
        .with_node::<LayoutNode, _>(id, |node| {
            let slices = node.modifier_slices();
            (
                slices.text_content().map(|text| text.to_string()),
                slices.draw_commands().len(),
                slices.text_content_rect(size),
            )
        })
        .expect("chip layout node");
    assert_eq!(content.as_deref(), Some("Tag"), "initial chip text matches");
    assert_eq!(draw_len, 1, "chip background draw preserved");
    assert_eq!(
        (content_rect.x, content_rect.y),
        (12.0, 6.0),
        "symmetric horizontal and vertical text inset preserved"
    );
    assert!(
        (content_rect.width - (size.width - 24.0)).abs() < 0.01
            && (content_rect.height - (size.height - 12.0)).abs() < 0.01,
        "symmetric padded text rect fits inside node bounds"
    );

    text_slot.get().expect("label state").set("Updated");
    while composition.process_invalid_scopes().expect("recompose") {}
    let updated_layout = layout_composition(&mut composition, VIEWPORT);
    let updated_chip = subject_box(&updated_layout);
    let updated_size = Size {
        width: updated_chip.rect.width,
        height: updated_chip.rect.height,
    };
    let (updated_content, updated_rect) = composition
        .applier_mut()
        .with_node::<LayoutNode, _>(id, |node| {
            let slices = node.modifier_slices();
            (
                slices.text_content().map(|text| text.to_string()),
                slices.text_content_rect(updated_size),
            )
        })
        .expect("updated chip layout node");
    assert_eq!(
        updated_content.as_deref(),
        Some("Updated"),
        "recomposed chip text updates through shared thin handle"
    );
    assert_eq!(
        (updated_rect.x, updated_rect.y),
        (12.0, 6.0),
        "updated chip keeps symmetric text inset"
    );

    // Also verify fully asymmetric padding on standalone slice collection.
    let asymmetric = collect_slices_from_modifier(
        &Modifier::empty()
            .padding_each(5.0, 3.0, 9.0, 7.0)
            .then(Modifier::empty().background(BLUE)),
    );
    assert_eq!(
        asymmetric.draw_commands().len(),
        1,
        "asymmetric padded draw preserved"
    );
}

#[test]
fn packed_full_float_background_matches_between_scene_and_modifier_slices() {
    let full_color = Color(1.0 / 7.0, 0.35, 0.75, 1.0);
    let cases = [
        (Modifier::empty().background(full_color), true),
        (
            Modifier::empty()
                .size_points(40.0, 20.0)
                .background(full_color)
                .rounded_corners(6.0),
            true,
        ),
        (
            Modifier::empty()
                .rounded_corners(6.0)
                .background(full_color),
            true,
        ),
        (
            Modifier::empty()
                .background(full_color)
                .size_points(40.0, 20.0)
                .rounded_corners(6.0),
            false,
        ),
    ];
    for (modifier, expect_inline) in cases {
        let mut composition = cranpose_ui::run_test_composition(move || {
            Box(modifier.clone(), BoxSpec::default(), || {});
        });
        let root = composition.root().expect("composition root");
        composition
            .with_runtime_applier(|applier| {
                cranpose_ui::measure_layout_with_options(
                    applier,
                    root,
                    VIEWPORT,
                    cranpose_ui::MeasureLayoutOptions {
                        collect_semantics: false,
                        build_layout_tree: false,
                    },
                )
            })
            .expect("measure layout");
        let (scene_color, scene_shape, mod_color, mod_shape) = composition
            .applier_mut()
            .with_node::<LayoutNode, _>(root, |node| {
                let size = node.layout_state().size();
                node.update_modifier_slices();
                let guard = node.scene_slices();
                let scene_slices = guard.as_slices();
                let (scene_color, scene_shape) = if let Some(bg) = scene_slices.single_background()
                {
                    (bg.color(), bg.shape_in(size))
                } else {
                    #[cfg(not(feature = "inspection"))]
                    assert!(
                        !expect_inline,
                        "full-float packed background with adjacent radius synthesizes inline"
                    );
                    #[cfg(feature = "inspection")]
                    let _ = expect_inline;
                    let cranpose_ui::DrawCommand::Background(bg) =
                        &scene_slices.general_draw_commands()[0]
                    else {
                        panic!("expected background draw command in general scene slices");
                    };
                    (bg.color(), bg.shape_in(size))
                };
                let slices = node.modifier_slices();
                let cranpose_ui::DrawCommand::Background(mod_bg) = &slices.draw_commands()[0]
                else {
                    panic!("expected background draw command");
                };
                (
                    scene_color,
                    scene_shape,
                    mod_bg.color(),
                    mod_bg.shape_in(size),
                )
            })
            .expect("subject layout node");
        assert_eq!(scene_color, full_color, "inline full-float color preserved");
        assert_eq!(
            scene_color, mod_color,
            "scene_slices and modifier_slices colors match"
        );
        assert_eq!(
            scene_shape, mod_shape,
            "scene_slices and modifier_slices shapes match"
        );
    }
}
