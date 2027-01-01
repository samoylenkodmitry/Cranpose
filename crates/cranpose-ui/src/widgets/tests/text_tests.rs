use std::{cell::Cell, rc::Rc};

use cranpose_core::{Composition, MemoryApplier, location_key};

use super::*;
use crate::run_test_composition;

#[test]
fn basic_text_creates_node() {
    let _app_context = crate::render_state::app_context_test_scope();
    let composition = run_test_composition(|| {
        BasicTextWithOptions(
            "Hello",
            Modifier::empty(),
            TextStyle::default(),
            TextLayoutOptions::default(),
        );
    });

    assert!(composition.root().is_some());
}

#[test]
fn text_with_options_creates_node() {
    let _app_context = crate::render_state::app_context_test_scope();
    let composition = run_test_composition(|| {
        TextWithOptions(
            "Hello",
            Modifier::empty(),
            TextStyle::default(),
            TextOptions {
                overflow: TextOverflow::Ellipsis,
                soft_wrap: false,
                max_lines: Some(1),
                ..TextOptions::default()
            },
        );
    });

    assert!(composition.root().is_some());
}

#[test]
fn basic_text_recomposes_when_dynamic_source_changes() {
    let _app_context = crate::render_state::app_context_test_scope();
    let mut composition = Composition::new(MemoryApplier::new());
    let runtime = composition.runtime_handle();
    let state = MutableState::with_runtime("Hello".to_string(), runtime);
    let resolutions = Rc::new(Cell::new(0));

    composition
        .render(location_key(file!(), line!(), column!()), {
            let text_state = state;
            let resolutions = Rc::clone(&resolutions);
            move || {
                let text_state = text_state;
                let resolutions = Rc::clone(&resolutions);
                BasicText(
                    DynamicTextSource::new(move || {
                        resolutions.set(resolutions.get() + 1);
                        crate::text::AnnotatedString::from(text_state.value())
                    }),
                    Modifier::empty(),
                    TextStyle::default(),
                    TextOverflow::Clip,
                    true,
                    usize::MAX,
                    1,
                );
            }
        })
        .expect("initial text render");

    assert_eq!(resolutions.get(), 1);

    state.set_value("World".to_string());
    composition
        .process_invalid_scopes()
        .expect("dynamic text recomposition");

    assert_eq!(resolutions.get(), 2);
}

fn groups_composed_by(content: impl FnMut() + 'static) -> usize {
    let _app_context = crate::render_state::app_context_test_scope();
    run_test_composition(content)
        .composition
        .debug_slot_table_stats()
        .group_count
}

#[test]
fn every_text_entry_point_composes_as_few_groups_as_the_basic_one() {
    let basic = groups_composed_by(|| {
        BasicTextWithOptions(
            "Hello",
            Modifier::empty(),
            TextStyle::default(),
            TextLayoutOptions::default(),
        );
    });
    let text = groups_composed_by(|| {
        Text("Hello", Modifier::empty(), TextStyle::default());
    });
    let with_options = groups_composed_by(|| {
        TextWithOptions(
            "Hello",
            Modifier::empty(),
            TextStyle::default(),
            TextOptions::default(),
        );
    });
    let basic_text = groups_composed_by(|| {
        BasicText(
            "Hello",
            Modifier::empty(),
            TextStyle::default(),
            TextOverflow::default(),
            true,
            usize::MAX,
            1,
        );
    });
    assert_eq!(
        (text, with_options, basic_text),
        (basic, basic, basic),
        "a wrapper composing through another text composable pays for its group, \
         its read observation and its snapshot on every recomposition"
    );
}

#[test]
fn empty_modifier_text_measures_updates_and_accepts_added_modifiers() {
    let _app_context = crate::render_state::app_context_test_scope();
    let mut composition = Composition::new(MemoryApplier::new());
    let runtime = composition.runtime_handle();
    let label = MutableState::with_runtime(String::from("T0001"), runtime.clone());
    let padded = MutableState::with_runtime(false, runtime);
    let key = location_key(file!(), line!(), column!());
    let mut content = move || {
        crate::widgets::Column(
            Modifier::empty(),
            crate::widgets::ColumnSpec::default(),
            move || {
                let modifier = if padded.value() {
                    Modifier::empty().padding(4.0)
                } else {
                    Modifier::empty()
                };
                Text(label.value(), modifier, TextStyle::default());
                Text(
                    String::from("T0001"),
                    Modifier::empty(),
                    TextStyle::default(),
                );
            },
        );
    };

    composition
        .render(key, &mut content)
        .expect("initial text column render");
    let root = composition.root().expect("root node");
    let bounds = crate::modifier::Size {
        width: 400.0,
        height: 200.0,
    };

    let measure_children = |comp: &Composition<MemoryApplier>| {
        let applier = comp.applier_handle();
        crate::layout::measure_layout(&applier, root, bounds).expect("layout measure");
        let tree = crate::layout::build_layout_tree_from_applier(&applier, root)
            .expect("layout tree")
            .expect("root layout");
        assert_eq!(
            tree.root().children.len(),
            2,
            "column must hold both text children"
        );
        (tree.root().children[0].rect, tree.root().children[1].rect)
    };

    let (first_initial, second_initial) = measure_children(&composition);
    assert!(
        first_initial.width > 0.0 && first_initial.height > 0.0,
        "initial text must measure to a non-empty size"
    );
    assert_eq!(
        (first_initial.width, first_initial.height),
        (second_initial.width, second_initial.height),
        "identical initial texts must measure identically"
    );

    label.set_value(String::from("T0001 wider text"));
    composition
        .reconcile(key, &mut content)
        .expect("text update reconcile");
    let (first_wide, second_after_update) = measure_children(&composition);
    assert!(
        first_wide.width > first_initial.width,
        "updated text must widen in place"
    );
    assert_eq!(
        (second_after_update.width, second_after_update.height),
        (second_initial.width, second_initial.height),
        "unchanged sibling text must keep its size"
    );

    padded.set_value(true);
    composition
        .reconcile(key, &mut content)
        .expect("modifier transition reconcile");
    let (first_padded, _) = measure_children(&composition);
    assert!(
        (first_padded.width - (first_wide.width + 8.0)).abs() < 0.5,
        "adding 4dp padding must add 8dp width"
    );
    assert!(
        (first_padded.height - (first_wide.height + 8.0)).abs() < 0.5,
        "adding 4dp padding must add 8dp height"
    );
}
