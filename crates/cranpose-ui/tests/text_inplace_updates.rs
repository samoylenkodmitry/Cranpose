use std::{cell::Cell, rc::Rc};

use cranpose_core::{MutableState, NodeId, rememberMutableStateOf};
use cranpose_ui::{
    Color, Column, ColumnSpec, LayoutBox, LayoutNode, LayoutTree, Modifier, ModifierNodeSlices,
    SemanticsRole, Size, Text, TextStyle, build_semantics_tree_from_applier, composable,
    text::{AnnotatedString, SpanStyle, TextAlign, TextDecoration, TextUnit},
};

use crate::text_measured_layout_integration::layout_composition;

fn first_text_box(layout: &LayoutTree) -> &LayoutBox {
    fn visit(node: &LayoutBox) -> Option<&LayoutBox> {
        if node.node_data.modifier_slices().text_content().is_some() {
            return Some(node);
        }
        node.children.iter().find_map(visit)
    }
    visit(layout.root()).expect("text layout node")
}

#[composable]
fn TickerText(source: MutableState<u32>, use_style_b: MutableState<bool>) {
    let value = source.get();
    let style_b = use_style_b.get();
    let style = TextStyle {
        span_style: SpanStyle {
            font_size: TextUnit::Sp(16.0),
            color: Some(Color(1.0, 1.0, 1.0, 1.0)),
            font_weight: Some(cranpose_ui::text::font::FontWeight::NORMAL),
            letter_spacing: if style_b {
                TextUnit::Sp(4.0)
            } else {
                TextUnit::Unspecified
            },
            text_decoration: if style_b {
                Some(TextDecoration::UNDERLINE)
            } else {
                None
            },
            ..Default::default()
        },
        paragraph_style: cranpose_ui::ParagraphStyle {
            text_align: if style_b {
                TextAlign::Center
            } else {
                TextAlign::Start
            },
            ..Default::default()
        },
    };
    match value {
        0 => {
            Text("Static", Modifier::empty(), style);
        }
        1 => {
            Text(format!("Count {value}"), Modifier::empty(), style);
        }
        2 => {
            Text("", Modifier::empty(), style);
        }
        3 => {
            Text(
                "Long plain buffer that exceeds twenty-four bytes cleanly across updates and more",
                Modifier::empty(),
                style,
            );
        }
        4 => {
            Text(
                format!("Short {value}"),
                Modifier::empty().width(180.0),
                style,
            );
        }
        _ => {
            let rich = AnnotatedString::builder()
                .append("Rich ")
                .push_style(SpanStyle {
                    alpha: Some(0.5),
                    ..Default::default()
                })
                .append("text")
                .pop()
                .to_annotated_string();
            Text(rich, Modifier::empty(), style);
        }
    }
}

fn semantic_text_value(composition: &mut cranpose_ui::TestComposition) -> Option<String> {
    let root = composition.root()?;
    let semantics = composition
        .with_runtime_applier(|applier| build_semantics_tree_from_applier(applier, root))
        .expect("semantics")?;
    let mut stack = vec![semantics.root()];
    while let Some(node) = stack.pop() {
        if let SemanticsRole::Text { value } = &node.role {
            return Some(value.as_str().to_owned());
        }
        stack.extend(node.children.iter());
    }
    None
}

#[test]
fn inplace_plain_text_and_style_updates_keep_layout_and_semantics_accurate() {
    let source_state = Rc::new(Cell::new(None));
    let style_state = Rc::new(Cell::new(None));
    let s_out = Rc::clone(&source_state);
    let b_out = Rc::clone(&style_state);

    let mut composition = cranpose_ui::run_test_composition(move || {
        let source = rememberMutableStateOf(|| 0u32);
        let style_b = rememberMutableStateOf(|| false);
        s_out.set(Some(source));
        b_out.set(Some(style_b));
        TickerText(source, style_b);
    });

    let source = source_state.get().expect("source state");
    let style_b = style_state.get().expect("style state");
    let viewport = Size::new(400.0, 200.0);
    let expected_texts = [
        (0, false, "Static"),
        (1, false, "Count 1"),
        (1, true, "Count 1"),
        (2, false, ""),
        (
            3,
            false,
            "Long plain buffer that exceeds twenty-four bytes cleanly across updates and more",
        ),
        (4, false, "Short 4"),
        (5, false, "Rich text"),
        (0, false, "Static"),
    ];

    let mut count_1_narrow = 0.0;
    let mut count_1_spaced = 0.0;
    for (step, alt_style, expected) in expected_texts {
        source.set(step);
        style_b.set(alt_style);
        composition
            .process_invalid_scopes()
            .expect("recompose text");
        let tree = layout_composition(&mut composition, viewport);
        let text_box = first_text_box(&tree);
        assert_eq!(
            text_box
                .node_data
                .modifier_slices()
                .text_content()
                .as_deref(),
            Some(expected),
            "step={step} alt_style={alt_style}"
        );
        if expected == "Count 1" {
            if alt_style {
                count_1_spaced = text_box.rect.width;
            } else {
                count_1_narrow = text_box.rect.width;
            }
        }
        assert_eq!(
            semantic_text_value(&mut composition).as_deref(),
            Some(expected)
        );
    }

    assert!(
        count_1_spaced > count_1_narrow,
        "styles differing only in letter_spacing/alignment must not share a stale style"
    );
}

#[test]
fn recent_text_styles_distinguish_more_than_sixteen_styles_sharing_size_color_weight() {
    let style_index = Rc::new(Cell::new(None));
    let out = Rc::clone(&style_index);
    let mut composition = cranpose_ui::run_test_composition(move || {
        let index = rememberMutableStateOf(|| 0u32);
        out.set(Some(index));
        let idx = index.get();
        let style = TextStyle {
            span_style: SpanStyle {
                font_size: TextUnit::Sp(14.0),
                color: Some(Color(0.2, 0.4, 0.6, 1.0)),
                font_weight: Some(cranpose_ui::text::font::FontWeight::MEDIUM),
                letter_spacing: TextUnit::Sp(
                    f32::from(u16::try_from(idx).expect("small index")) * 0.5,
                ),
                ..Default::default()
            },
            ..Default::default()
        };
        Text("Probe", Modifier::empty(), style);
    });
    let index = style_index.get().expect("style state");
    let mut widths = Vec::new();
    for i in 0..24u32 {
        index.set(i);
        composition
            .process_invalid_scopes()
            .expect("recompose style");
        let tree = layout_composition(&mut composition, Size::new(500.0, 100.0));
        widths.push(first_text_box(&tree).rect.width);
    }
    for pair in widths.windows(2) {
        assert!(
            pair[1] > pair[0],
            "expected increasing width as letter_spacing increases, got {widths:?}"
        );
    }
    // Re-check style 0 after 24 distinct styles rotated the MRU list.
    index.set(0);
    composition
        .process_invalid_scopes()
        .expect("recompose style 0");
    let tree = layout_composition(&mut composition, Size::new(500.0, 100.0));
    assert_eq!(
        first_text_box(&tree).rect.width.to_bits(),
        widths[0].to_bits()
    );
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SlabTextPhase {
    Initial,
    UpdatedInPlace,
    PromotedWithPadding,
    Cleared,
    Refilled,
}

fn collect_semantic_texts(composition: &mut cranpose_ui::TestComposition) -> Vec<String> {
    let root = composition.root().expect("root node");
    let semantics = composition
        .with_runtime_applier(|applier| build_semantics_tree_from_applier(applier, root))
        .expect("semantics")
        .expect("semantics tree");
    let mut out = Vec::new();
    let mut stack = vec![semantics.root()];
    while let Some(node) = stack.pop() {
        if let SemanticsRole::Text { value } = &node.role {
            out.push(value.as_str().to_owned());
        }
        for child in node.children.iter().rev() {
            stack.push(child);
        }
    }
    out
}

fn compose_slab_text_column(
    current: SlabTextPhase,
    count: usize,
    target: usize,
    target_out: &Rc<Cell<Option<NodeId>>>,
) {
    let style = TextStyle {
        span_style: SpanStyle {
            font_size: TextUnit::Sp(14.0),
            ..Default::default()
        },
        ..Default::default()
    };
    if current == SlabTextPhase::Cleared {
        return;
    }
    let key_base = if current == SlabTextPhase::Refilled {
        10_000
    } else {
        0
    };
    for i in 0..count {
        let (label, modifier) = match current {
            SlabTextPhase::Refilled => (format!("Fresh {i}"), Modifier::empty()),
            SlabTextPhase::UpdatedInPlace if i == target => {
                ("Updated 255".to_owned(), Modifier::empty())
            }
            SlabTextPhase::PromotedWithPadding if i == target => {
                ("Promoted 255".to_owned(), Modifier::empty().padding(12.0))
            }
            _ => (format!("Item {i}"), Modifier::empty()),
        };
        let id = cranpose_core::key(key_base + i, || Text(label, modifier, style.clone()));
        if i == target {
            target_out.set(Some(id));
        }
    }
}

fn assert_child_text(tree: &LayoutTree, index: usize, expected: &str, msg: &str) {
    assert_eq!(
        tree.root().children[index]
            .node_data
            .modifier_slices()
            .text_content()
            .as_deref(),
        Some(expected),
        "{msg}"
    );
}

#[test]
fn many_plain_texts_survive_chunk_boundaries_promotion_snapshots_and_recycling() {
    const COUNT: usize = 300;
    const TARGET: usize = 255;

    let phase_state: Rc<Cell<Option<MutableState<SlabTextPhase>>>> = Rc::default();
    let phase_out = Rc::clone(&phase_state);
    let target_id: Rc<Cell<Option<NodeId>>> = Rc::default();
    let target_out = Rc::clone(&target_id);

    let mut composition = cranpose_ui::run_test_composition(move || {
        let phase = rememberMutableStateOf(|| SlabTextPhase::Initial);
        phase_out.set(Some(phase));
        let current = phase.get();
        let target_out = Rc::clone(&target_out);
        Column(Modifier::empty(), ColumnSpec::default(), move || {
            compose_slab_text_column(current, COUNT, TARGET, &target_out);
        });
    });

    let phase = phase_state.get().expect("phase state");
    let viewport = Size::new(600.0, 20_000.0);
    let step = |composition: &mut cranpose_ui::TestComposition, next: SlabTextPhase| {
        phase.set(next);
        while composition.process_invalid_scopes().expect("recompose") {}
        layout_composition(composition, viewport)
    };

    let initial_tree = layout_composition(&mut composition, viewport);
    assert_eq!(initial_tree.root().children.len(), COUNT, "initial count");
    assert_child_text(&initial_tree, 0, "Item 0", "chunk 0 first slot");
    assert_child_text(&initial_tree, TARGET, "Item 255", "chunk 0 last slot");
    assert_child_text(&initial_tree, 256, "Item 256", "chunk 1 first slot");
    let initial_target_rect = initial_tree.root().children[TARGET].rect;
    let initial_semantics = collect_semantic_texts(&mut composition);
    assert_eq!(initial_semantics.len(), COUNT, "initial semantic count");
    assert_eq!(
        initial_semantics[256], "Item 256",
        "semantic text across slab chunk boundary"
    );

    let updated_tree = step(&mut composition, SlabTextPhase::UpdatedInPlace);
    let updated_rect = updated_tree.root().children[TARGET].rect;
    let id = target_id.get().expect("target node id");
    let held_snapshot: Rc<ModifierNodeSlices> = composition
        .applier_mut()
        .with_node::<LayoutNode, _>(id, LayoutNode::modifier_slices_snapshot)
        .expect("target layout node");
    assert_eq!(
        held_snapshot.text_content().as_deref(),
        Some("Updated 255"),
        "snapshot reads in-place updated slab text"
    );

    let promoted_tree = step(&mut composition, SlabTextPhase::PromotedWithPadding);
    assert_child_text(&promoted_tree, TARGET, "Promoted 255", "promoted text");
    let promoted_rect = promoted_tree.root().children[TARGET].rect;
    assert!(
        promoted_rect.height >= updated_rect.height + 23.0
            && promoted_rect.width >= initial_target_rect.width + 23.0,
        "promoted text node applies padding ({promoted_rect:?} vs {updated_rect:?})"
    );
    assert_eq!(
        held_snapshot.text_content().as_deref(),
        Some("Updated 255"),
        "held snapshot retains pre-promotion text after slab promotion"
    );
    assert_eq!(
        collect_semantic_texts(&mut composition)[TARGET],
        "Promoted 255",
        "semantics reflect promoted text node"
    );

    let cleared_tree = step(&mut composition, SlabTextPhase::Cleared);
    assert_eq!(cleared_tree.root().children.len(), 0, "cleared count");
    assert_eq!(
        held_snapshot.text_content().as_deref(),
        Some("Updated 255"),
        "held snapshot stays valid after all live texts are disposed"
    );

    let refilled_tree = step(&mut composition, SlabTextPhase::Refilled);
    assert_eq!(refilled_tree.root().children.len(), COUNT, "refilled count");
    assert_child_text(&refilled_tree, 0, "Fresh 0", "reused slot 0");
    assert_child_text(&refilled_tree, TARGET, "Fresh 255", "reused target slot");
    assert_eq!(
        held_snapshot.text_content().as_deref(),
        Some("Updated 255"),
        "held snapshot stays isolated from reused slab slots"
    );
    drop(held_snapshot);
    assert_eq!(
        collect_semantic_texts(&mut composition)[TARGET],
        "Fresh 255",
        "final semantics after snapshot drop"
    );
}

#[test]
fn recycling_more_than_eight_partial_text_slab_chunks_reuses_slots_cleanly() {
    // 10 full 256-slot chunks (2,560 texts): remove odd indices to create 10
    // partial chunks simultaneously (exceeding any fixed partial-list cap),
    // then refill and verify every slot's layout and semantics.
    const TOTAL: usize = 2_560;

    let phase_state: Rc<Cell<Option<MutableState<u8>>>> = Rc::default();
    let phase_out = Rc::clone(&phase_state);
    let mut composition = cranpose_ui::run_test_composition(move || {
        let phase = rememberMutableStateOf(|| 0_u8);
        phase_out.set(Some(phase));
        let current = phase.get();
        let style = TextStyle {
            span_style: SpanStyle {
                font_size: TextUnit::Sp(12.0),
                ..Default::default()
            },
            ..Default::default()
        };
        Column(Modifier::empty(), ColumnSpec::default(), move || {
            match current {
                0 => {
                    for i in 0..TOTAL {
                        cranpose_core::key(i, || {
                            Text(format!("Slot {i}"), Modifier::empty(), style.clone());
                        });
                    }
                }
                1 => {
                    // Keep only even indices so every one of the 10 chunks stays
                    // alive as a partial chunk with 128 free slots.
                    for i in (0..TOTAL).step_by(2) {
                        cranpose_core::key(i, || {
                            Text(format!("Slot {i}"), Modifier::empty(), style.clone());
                        });
                    }
                }
                _ => {
                    // Keep even indices and allocate fresh keyed odd texts that
                    // reuse the freed slots across all 10 partial chunks.
                    for i in 0..TOTAL {
                        let key = if i % 2 == 0 { i } else { 100_000 + i };
                        let label = if i % 2 == 0 {
                            format!("Slot {i}")
                        } else {
                            format!("Reused {i}")
                        };
                        cranpose_core::key(key, || {
                            Text(label, Modifier::empty(), style.clone());
                        });
                    }
                }
            }
        });
    });

    let phase = phase_state.get().expect("phase state");
    let viewport = Size::new(600.0, 200_000.0);
    let tree0 = layout_composition(&mut composition, viewport);
    assert_eq!(tree0.root().children.len(), TOTAL, "phase 0 count");

    phase.set(1);
    while composition
        .process_invalid_scopes()
        .expect("recompose phase 1")
    {}
    let tree1 = layout_composition(&mut composition, viewport);
    assert_eq!(tree1.root().children.len(), TOTAL / 2, "phase 1 half count");
    assert_child_text(&tree1, 0, "Slot 0", "phase 1 kept even slot");
    assert_child_text(&tree1, 128, "Slot 256", "phase 1 chunk 1 kept slot");

    phase.set(2);
    while composition
        .process_invalid_scopes()
        .expect("recompose phase 2")
    {}
    let tree2 = layout_composition(&mut composition, viewport);
    assert_eq!(tree2.root().children.len(), TOTAL, "phase 2 refilled count");
    assert_child_text(&tree2, 1, "Reused 1", "phase 2 reused chunk 0 slot");
    assert_child_text(
        &tree2,
        TOTAL - 1,
        "Reused 2559",
        "phase 2 reused chunk 9 slot",
    );
    let semantics = collect_semantic_texts(&mut composition);
    assert_eq!(semantics.len(), TOTAL, "phase 2 semantic count");
    assert_eq!(
        semantics[2_305], "Reused 2305",
        "phase 2 chunk 9 semantic text"
    );
}

#[test]
fn wrapped_multiline_texts_resize_across_widths_and_reuse_cold_measurement_slots() {
    const COUNT: usize = 64;

    let round_state: Rc<Cell<Option<MutableState<u8>>>> = Rc::default();
    let round_out = Rc::clone(&round_state);
    let mut composition = cranpose_ui::run_test_composition(move || {
        let round = rememberMutableStateOf(|| 0_u8);
        round_out.set(Some(round));
        let current = round.get();
        let style = TextStyle::default();
        // `width(IntrinsicSize::Max)` populates `ColdMeasurement::intrinsics`
        // (exercising the `ColdMeasurements` slab alloc/read/free/reuse path),
        // while the column of wrapped multi-line texts exercises inline 3-value
        // `ConstraintsHold` reuse across alternating widths.
        Column(
            Modifier::empty().fill_max_width(),
            ColumnSpec::default(),
            move || {
                if current == 1 {
                    return;
                }
                let key_offset = if current == 2 { 1_000 } else { 0 };
                for i in 0..COUNT {
                    cranpose_core::key(key_offset + i, || {
                        let modifier = if i < 8 {
                            Modifier::empty()
                                .width_intrinsic(cranpose_ui_layout::IntrinsicSize::Min)
                        } else {
                            Modifier::empty()
                        };
                        Text(
                            format!("Text {i} takes two lines or three at this width"),
                            modifier,
                            style.clone(),
                        );
                    });
                }
            },
        );
    });

    let round = round_state.get().expect("round state");
    let narrow = layout_composition(&mut composition, Size::new(200.0, 20_000.0));
    let wide = layout_composition(&mut composition, Size::new(260.0, 20_000.0));
    assert_eq!(narrow.root().children.len(), COUNT, "narrow count");
    assert_eq!(wide.root().children.len(), COUNT, "wide count");
    let narrow_h = narrow.root().children[16].rect.height;
    let wide_h = wide.root().children[16].rect.height;
    assert!(
        narrow_h >= wide_h && narrow_h > 0.0,
        "wrapped text stays at least as tall at narrow width ({narrow_h} vs {wide_h})"
    );

    // Repeat alternating widths to verify cached wrapped measurements remain exact.
    let narrow_again = layout_composition(&mut composition, Size::new(200.0, 20_000.0));
    let wide_again = layout_composition(&mut composition, Size::new(260.0, 20_000.0));
    assert_eq!(
        narrow_again.root().children[16].rect.height.to_bits(),
        narrow_h.to_bits(),
        "repeated narrow width matches initial wrapped height"
    );
    assert_eq!(
        wide_again.root().children[16].rect.height.to_bits(),
        wide_h.to_bits(),
        "repeated wide width matches initial wrapped height"
    );

    // Clear (freeing cold measurement slab slots) and refill with new keys.
    round.set(1);
    while composition
        .process_invalid_scopes()
        .expect("recompose clear")
    {}
    let cleared = layout_composition(&mut composition, Size::new(200.0, 20_000.0));
    assert_eq!(cleared.root().children.len(), 0, "cleared count");

    round.set(2);
    while composition
        .process_invalid_scopes()
        .expect("recompose refill")
    {}
    let refilled_narrow = layout_composition(&mut composition, Size::new(200.0, 20_000.0));
    assert_eq!(
        refilled_narrow.root().children.len(),
        COUNT,
        "refilled count"
    );
    assert_eq!(
        refilled_narrow.root().children[16].rect.height.to_bits(),
        narrow_h.to_bits(),
        "refilled wrapped text matches narrow height after cold slab reuse"
    );
}
