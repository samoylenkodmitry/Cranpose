use std::{cell::Cell, rc::Rc};

use cranpose_core::{MutableState, rememberMutableStateOf};
use cranpose_ui::{
    Color, LayoutBox, LayoutTree, Modifier, SemanticsRole, Size, Text, TextStyle,
    build_semantics_tree_from_applier, composable,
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
