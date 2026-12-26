//! A text whose string changes, and nothing else about it, as a ticker's
//! does, draws its new string after a scene update, as a fresh scene does.

use cranpose_core::MutableState;
use cranpose_render_common::{
    graph_scene::Scene,
    scene_store::{ItemRef, LayerRef},
    text_paint::TextPaint,
};
use cranpose_ui::{
    Color, Column, ColumnSpec, Modifier, Size, Text, TextStyle, run_test_composition,
    text::{AnnotatedString, SpanStyle},
};

use crate::scene_probe::{fresh_graph, initial_graph, painted_text, update_scene};

const VIEWPORT: Size = Size::new(240.0, 120.0);

fn painted(scene: &Scene) -> Vec<String> {
    let mut out = Vec::new();
    painted_text(scene.root_layer().expect("a scene"), &mut out);
    out
}

#[test]
fn a_text_that_changes_only_its_string_draws_each_new_string() {
    let text = std::rc::Rc::new(std::cell::Cell::new(None::<MutableState<&'static str>>));
    let slot = std::rc::Rc::clone(&text);
    let mut composition = run_test_composition(move || {
        let slot = std::rc::Rc::clone(&slot);
        Column(Modifier::empty(), ColumnSpec::default(), move || {
            let price = cranpose_core::rememberMutableStateOf(|| "$100.00");
            slot.set(Some(price));
            Text(
                price.get(),
                Modifier::empty().padding(4.0),
                TextStyle::default(),
            );
            Text("static", Modifier::empty(), TextStyle::default());
        });
    });
    let root = composition.root().expect("root");
    let mut graph = initial_graph(&mut composition, root, VIEWPORT);
    let price = text.get().expect("price state");
    // Back to an earlier string too: the node must not keep the one before.
    for value in ["$101.50", "$100.00", "$99.25"] {
        price.set(value);
        update_scene(&mut composition, root, VIEWPORT, &mut graph);
        let drawn = painted(&graph);
        assert!(
            drawn.iter().any(|text| text == value),
            "the scene draws {value}: {drawn:?}"
        );
        assert_eq!(
            drawn,
            painted(&fresh_graph(&mut composition, root)),
            "the updated scene draws what a fresh one does"
        );
    }
}

fn text_paints(layer: LayerRef<'_>, out: &mut Vec<(String, TextPaint)>) {
    for item in layer.items() {
        match item {
            ItemRef::Layer(child) | ItemRef::Leaf(child) => text_paints(child, out),
            ItemRef::Text(text) => {
                assert_eq!(
                    text.paint().style_hash,
                    text.text_style.render_hash(),
                    "{} paints under its own style's hash",
                    text.render_text.text()
                );
                out.push((text.render_text.text().to_owned(), *text.paint()));
            }
            ItemRef::Draw(_) | ItemRef::Run(_) | ItemRef::Shape(_) => {}
        }
    }
}

fn painted_with_paint(scene: &Scene) -> Vec<(String, TextPaint)> {
    let mut out = Vec::new();
    text_paints(scene.root_layer().expect("a scene"), &mut out);
    out
}

#[test]
fn a_text_restyled_or_changed_in_place_paints_as_a_fresh_scene_does() {
    const RED: Color = Color(0.8, 0.1, 0.1, 1.0);
    const GREEN: Color = Color(0.1, 0.6, 0.2, 1.0);
    type Price = (MutableState<&'static str>, MutableState<Color>);
    let states = std::rc::Rc::new(std::cell::Cell::new(None::<Price>));
    let slot = std::rc::Rc::clone(&states);
    let mut composition = run_test_composition(move || {
        let slot = std::rc::Rc::clone(&slot);
        Column(Modifier::empty(), ColumnSpec::default(), move || {
            let price = cranpose_core::rememberMutableStateOf(|| "$100.00");
            let color = cranpose_core::rememberMutableStateOf(|| RED);
            slot.set(Some((price, color)));
            Text(
                price.get(),
                Modifier::empty(),
                TextStyle::from_span_style(SpanStyle {
                    color: Some(color.get()),
                    ..SpanStyle::default()
                }),
            );
        });
    });
    let root = composition.root().expect("root");
    let mut graph = initial_graph(&mut composition, root, VIEWPORT);
    let (price, color) = states.get().expect("price states");
    for (value, tint) in [
        ("$100.00", GREEN),
        ("$99.25", GREEN),
        ("$98.00", RED),
        ("$98.00", GREEN),
    ] {
        price.set(value);
        color.set(tint);
        update_scene(&mut composition, root, VIEWPORT, &mut graph);
        let painted = painted_with_paint(&graph);
        assert_eq!(painted.len(), 1);
        assert_eq!(painted[0].0, value);
        assert_eq!(painted[0].1.color, tint, "{value}");
        let srgb = tint.srgb_8bit();
        let expected_rgba = {
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "srgb_8bit yields finite channels in 0.0..=1.0"
            )]
            [
                (srgb.0 * 255.0 + 0.5) as u8,
                (srgb.1 * 255.0 + 0.5) as u8,
                (srgb.2 * 255.0 + 0.5) as u8,
                (srgb.3 * 255.0 + 0.5) as u8,
            ]
        };
        assert_eq!(
            painted[0].1.color_rgba8(),
            Some(expected_rgba),
            "{value} prequantized rgba8 matches srgb_8bit"
        );
        assert_eq!(
            painted,
            painted_with_paint(&fresh_graph(&mut composition, root)),
            "the updated scene paints what a fresh one does"
        );
    }
}

// A span paints its own range, so the node's paint follows the spans of the
// string that it shows now.
#[test]
fn a_text_that_gains_a_span_and_loses_it_paints_as_a_fresh_scene_does() {
    let marked = |text: &str| {
        AnnotatedString::builder()
            .push_style(SpanStyle {
                background: Some(Color(0.9, 0.8, 0.1, 1.0)),
                alpha: Some(0.5),
                ..SpanStyle::default()
            })
            .append(text)
            .pop()
            .to_annotated_string()
    };
    let text = std::rc::Rc::new(std::cell::Cell::new(None::<MutableState<AnnotatedString>>));
    let slot = std::rc::Rc::clone(&text);
    let mut composition = run_test_composition(move || {
        let shown = cranpose_core::rememberMutableStateOf(|| AnnotatedString::from("$100.00"));
        slot.set(Some(shown));
        Text(shown.get(), Modifier::empty(), TextStyle::default());
    });
    let root = composition.root().expect("root");
    let mut graph = initial_graph(&mut composition, root, VIEWPORT);
    let shown = text.get().expect("the text's state");
    for (value, plain) in [
        (AnnotatedString::from("$101.50"), true),
        (marked("$101.50"), false),
        (marked("$99.25"), false),
        (AnnotatedString::from("$99.25"), true),
        (AnnotatedString::from("$98.00"), true),
    ] {
        shown.set(value.clone());
        update_scene(&mut composition, root, VIEWPORT, &mut graph);
        let painted = painted_with_paint(&graph);
        assert_eq!(painted.len(), 1);
        assert_eq!(painted[0].0, value.text());
        assert_eq!(painted[0].1.plain, plain, "{value:?}");
        assert_eq!(
            painted,
            painted_with_paint(&fresh_graph(&mut composition, root)),
            "the updated scene paints what a fresh one does"
        );
    }
}

// A dialog clears its message in the same update in which it adds a button.
// The message is a leaf in the draws of the dialog, and it stops drawing.
#[test]
fn a_text_that_becomes_empty_beside_a_new_child_leaves_the_scene() {
    type Dialog = (MutableState<&'static str>, MutableState<usize>);
    let states = std::rc::Rc::new(std::cell::Cell::new(None::<Dialog>));
    let slot = std::rc::Rc::clone(&states);
    let mut composition = run_test_composition(move || {
        let slot = std::rc::Rc::clone(&slot);
        Column(Modifier::empty(), ColumnSpec::default(), move || {
            let message = cranpose_core::rememberMutableStateOf(|| "Reading");
            let buttons = cranpose_core::rememberMutableStateOf(|| 0);
            slot.set(Some((message, buttons)));
            Text("title", Modifier::empty(), TextStyle::default());
            Column(Modifier::empty(), ColumnSpec::default(), move || {
                for name in ["one", "two"].into_iter().take(buttons.get()) {
                    Text(name, Modifier::empty().padding(4.0), TextStyle::default());
                }
            });
            Text(message.get(), Modifier::empty(), TextStyle::default());
            for name in ["three", "four"].into_iter().take(buttons.get()) {
                Text(name, Modifier::empty().padding(4.0), TextStyle::default());
            }
        });
    });
    let root = composition.root().expect("root");
    let mut graph = initial_graph(&mut composition, root, VIEWPORT);
    let (message, buttons) = states.get().expect("dialog states");
    for (value, count) in [("", 2), ("Copied", 1), ("", 1), ("Copied", 1), ("", 0)] {
        message.set(value);
        buttons.set(count);
        update_scene(&mut composition, root, VIEWPORT, &mut graph);
        assert_eq!(
            painted(&graph),
            painted(&fresh_graph(&mut composition, root)),
            "the updated scene draws what a fresh one does"
        );
    }
}
