use std::rc::Rc;

use cranpose_foundation::text::{TextFieldLineLimits, TextFieldState};
use cranpose_ui::{
    BasicTextFieldOptions, BasicTextFieldWithOptions, Column, ColumnSpec, LayoutBox, LayoutEngine,
    LayoutTree, Modifier, SemanticsNode, SemanticsRole, Size, Text,
    build_semantics_tree_from_applier,
};

use crate::text_contract::{CHAR_WIDTH, contract_style, layout_lines};

const BODY: &str = "aaaa bbbb cccc";

fn find_box<'a>(
    node: &'a LayoutBox,
    matches: &impl Fn(&LayoutBox) -> bool,
) -> Option<&'a LayoutBox> {
    if matches(node) {
        return Some(node);
    }
    node.children
        .iter()
        .find_map(|child| find_box(child, matches))
}

pub(crate) fn lay_out_in_column<R>(
    content: impl Fn() + 'static,
    inspect: impl FnOnce(&LayoutTree) -> R,
) -> R {
    let content: Rc<dyn Fn()> = Rc::new(content);
    let mut composition = cranpose_ui::run_test_composition(move || {
        let content = Rc::clone(&content);
        Column(Modifier::empty(), ColumnSpec::default(), move || content());
    });
    inspect(&layout_composition(
        &mut composition,
        Size::new(300.0, 300.0),
    ))
}

pub(crate) fn layout_composition(
    composition: &mut cranpose_ui::TestComposition,
    viewport: Size,
) -> LayoutTree {
    let root = composition.root().expect("composition root");
    let handle = composition.runtime_handle();
    let applier = composition.applier_handle();
    applier.borrow().set_runtime_handle(handle);
    let layout = applier.compute_layout(root, viewport).expect("layout");
    applier.borrow().clear_runtime_handle();
    layout
}

fn measured_body_lines(layout: &LayoutTree) -> Vec<String> {
    let body_box = find_box(layout.root(), &|node| {
        node.node_data.modifier_slices().text_content().as_deref() == Some(BODY)
    })
    .expect("body box");
    layout_lines(
        &body_box
            .node_data
            .modifier_slices()
            .measured_text_layout()
            .expect("a measured body exposes its layout"),
    )
}

fn text_field_lines(line_limits: TextFieldLineLimits) -> Vec<String> {
    lay_out_in_column(
        move || {
            let state = cranpose_core::remember(|| TextFieldState::new(BODY)).with(|state| *state);
            BasicTextFieldWithOptions(
                state,
                Modifier::empty().width(10.0 * CHAR_WIDTH),
                BasicTextFieldOptions {
                    line_limits,
                    text_style: contract_style(),
                    ..BasicTextFieldOptions::default()
                },
            );
        },
        measured_body_lines,
    )
}

#[test]
fn measured_text_layout_is_the_layout_text_measured_under_its_own_constraint() {
    lay_out_in_column(
        || {
            Text(
                BODY,
                Modifier::empty().width(10.0 * CHAR_WIDTH),
                contract_style(),
            );
        },
        |layout| {
            assert_eq!(measured_body_lines(layout), ["aaaa bbbb", "cccc"]);

            let column_box = find_box(layout.root(), &|node| {
                node.node_data.modifier_slices().text_content().is_none()
            })
            .expect("column box");
            assert!(
                column_box
                    .node_data
                    .modifier_slices()
                    .measured_text_layout()
                    .is_none()
            );
        },
    );
}

#[test]
fn measured_text_layout_of_a_text_field_wraps_at_the_field_s_own_constraint() {
    assert_eq!(
        text_field_lines(TextFieldLineLimits::default()),
        ["aaaa bbbb", "cccc"],
        "a multi-line field wraps at its own width, not the column's"
    );
    assert_eq!(
        text_field_lines(TextFieldLineLimits::SingleLine),
        [BODY],
        "a single-line field never wraps; it pans"
    );
}

fn text_box_layout(layout: &LayoutTree, text: &str) -> (Vec<String>, Size) {
    let text_box = find_box(layout.root(), &|node| {
        node.node_data.modifier_slices().text_content().as_deref() == Some(text)
    })
    .expect("text box");
    let lines = layout_lines(
        &text_box
            .node_data
            .modifier_slices()
            .measured_text_layout()
            .expect("a measured text exposes its layout"),
    );
    (lines, Size::new(text_box.rect.width, text_box.rect.height))
}

#[test]
fn a_text_that_changes_in_place_lays_out_as_a_text_composed_with_its_string() {
    let strings: [&'static str; 5] = [BODY, "dd ee", BODY, "ffff gggg hhhh iiii", "dd ee"];
    let width = 10.0 * CHAR_WIDTH;
    let composed: Vec<_> = strings
        .iter()
        .map(|&text| {
            lay_out_in_column(
                move || {
                    Text(text, Modifier::empty().width(width), contract_style());
                },
                |layout| text_box_layout(layout, text),
            )
        })
        .collect();

    let mut composition = cranpose_ui::run_test_composition(|| {});
    let value = cranpose_core::MutableState::with_runtime(
        strings[0].to_string(),
        composition.runtime_handle(),
    );
    composition
        .render(
            cranpose_core::location_key(file!(), line!(), column!()),
            move || {
                Column(Modifier::empty(), ColumnSpec::default(), move || {
                    Text(
                        value.value(),
                        Modifier::empty().width(width),
                        contract_style(),
                    );
                });
            },
        )
        .expect("text composition");
    for (text, expected) in strings.iter().zip(&composed) {
        value.set_value(text.to_string());
        while composition.process_invalid_scopes().expect("text change") {}
        let layout = layout_composition(&mut composition, Size::new(300.0, 300.0));
        assert_eq!(&text_box_layout(&layout, text), expected, "{text}");
    }
}

fn semantics_texts(node: &SemanticsNode, out: &mut Vec<String>) {
    if let SemanticsRole::Text { value } = &node.role {
        out.push(value.as_str().to_owned());
    }
    for child in &node.children {
        semantics_texts(child, out);
    }
}

#[test]
fn a_text_that_changes_in_place_names_each_new_string_to_semantics() {
    let mut composition = cranpose_ui::run_test_composition(|| {});
    let value =
        cranpose_core::MutableState::with_runtime(BODY.to_string(), composition.runtime_handle());
    composition
        .render(
            cranpose_core::location_key(file!(), line!(), column!()),
            move || {
                Column(Modifier::empty(), ColumnSpec::default(), move || {
                    Text(value.value(), Modifier::empty(), contract_style());
                    Text("static", Modifier::empty(), contract_style());
                });
            },
        )
        .expect("text composition");
    let _ = layout_composition(&mut composition, Size::new(300.0, 300.0));
    // Back to an earlier string too: the node must not keep the one before.
    for text in ["dd ee", BODY, "ffff"] {
        value.set_value(text.to_string());
        while composition.process_invalid_scopes().expect("text change") {}
        let _ = layout_composition(&mut composition, Size::new(300.0, 300.0));
        let root = composition.root().expect("composition root");
        let tree = composition
            .with_runtime_applier(|applier| build_semantics_tree_from_applier(applier, root))
            .expect("semantics")
            .expect("a semantics tree");
        let mut texts = Vec::new();
        semantics_texts(tree.root(), &mut texts);
        assert_eq!(texts, [text, "static"], "{text}");
    }
}

#[test]
fn a_text_s_smallest_intrinsic_width_is_its_widest_word() {
    for (text, lines, width) in [
        (BODY, vec!["aaaa", "bbbb", "cccc"], 4.0 * CHAR_WIDTH),
        ("x  wwwwww  y", vec!["x", "wwwwww", "y"], 6.0 * CHAR_WIDTH),
        ("日本語", vec!["日", "本", "語"], CHAR_WIDTH),
    ] {
        lay_out_in_column(
            move || {
                cranpose_ui::Box(
                    Modifier::empty().width_intrinsic(cranpose_ui::IntrinsicSize::Min),
                    cranpose_ui::BoxSpec::default(),
                    move || {
                        Text(text, Modifier::empty(), contract_style());
                    },
                );
            },
            |layout| {
                let (measured, size) = text_box_layout(layout, text);
                assert_eq!(measured, lines, "{text}");
                assert_eq!(size.width, width, "{text}");
            },
        );
    }
}

#[test]
fn text_with_preceding_layout_modifiers_reports_placed_drawn_rect() {
    let mut composition = cranpose_ui::run_test_composition(|| {
        Column(Modifier::empty(), ColumnSpec::default(), || {
            Text(
                "shifted",
                Modifier::empty()
                    .offset(12.0, 8.0)
                    .width(10.0 * CHAR_WIDTH)
                    .height(40.0),
                contract_style(),
            );
            Text(
                "centered",
                Modifier::empty()
                    .size_points(200.0, 80.0)
                    .required_size(Size::new(80.0, 24.0)),
                contract_style(),
            );
            Text("padded", Modifier::empty().padding(6.0), contract_style());
        });
    });
    let layout = layout_composition(&mut composition, Size::new(300.0, 300.0));
    for (label, expected_origin, expected_size) in [
        ("shifted", (0.0_f32, 0.0_f32), None),
        ("centered", (60.0, 28.0), Some((80.0_f32, 24.0_f32))),
        ("padded", (6.0, 6.0), None),
    ] {
        let text_box = find_box(layout.root(), &|node| {
            node.node_data.modifier_slices().text_content().as_deref() == Some(label)
        })
        .expect("text box");
        let size = Size::new(text_box.rect.width, text_box.rect.height);
        let (scene_rect, slices_rect) = composition
            .applier_mut()
            .with_node::<cranpose_ui::LayoutNode, _>(text_box.node_id, |node| {
                node.update_modifier_slices();
                let scene_guard = node.scene_slices();
                let scene_rect = scene_guard
                    .as_slices()
                    .drawn_text(size)
                    .expect("scene drawn text")
                    .rect;
                let slices_rect = node
                    .modifier_slices()
                    .drawn_text(size)
                    .expect("modifier slices drawn text")
                    .rect;
                (scene_rect, slices_rect)
            })
            .expect("text layout node");
        assert_eq!(
            (scene_rect.x, scene_rect.y),
            expected_origin,
            "scene_slices drawn rect origin for {label}"
        );
        if let Some(expected_size) = expected_size {
            assert_eq!(
                (scene_rect.width, scene_rect.height),
                expected_size,
                "scene_slices drawn rect size for {label}"
            );
        }
        assert_eq!(
            scene_rect, slices_rect,
            "scene_slices and modifier_slices drawn rect match for {label}"
        );
    }
}
