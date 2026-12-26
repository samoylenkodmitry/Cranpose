use std::{
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use cranpose_ui::{
    AppContext, Constraints, LayoutNode, MeasureResult, Modifier, RecordedRenderScene,
    SubcomposeLayoutNode, SubcomposeMeasureScopeImpl, ZoomState, command_draw_scope,
    format_layout_tree, format_modifier_chain, format_render_scene, format_screen_summary,
    install_modifier_chain_trace, log_layout_tree, log_modifier_chain, log_render_scene,
    log_screen_summary, measure_layout, run_test_composition,
};
use cranpose_ui_graphics::Size;

fn measured() -> cranpose_ui::LayoutTree {
    let composition = run_test_composition(|| {
        cranpose_ui::widgets::box_widget::Box(
            Modifier::empty().size(Size::new(40.0, 20.0)),
            cranpose_ui::widgets::box_widget::BoxSpec::default(),
            || {},
        );
    });
    let root = composition.root().expect("a composed root");
    let handle = composition.runtime_handle();
    let applier = composition.applier_handle();
    applier.borrow().set_runtime_handle(handle);
    let tree = measure_layout(&applier, root, Size::new(200.0, 200.0))
        .expect("the tree measures")
        .into_layout_tree()
        .expect("a layout tree");
    applier.borrow().clear_runtime_handle();
    tree
}

#[test]
fn the_layout_formatter_describes_the_tree_it_is_given() {
    let tree = measured();
    let text = format_layout_tree(&tree);
    assert!(
        text.contains("LAYOUT TREE"),
        "the layout dump lost its header: {text}"
    );
    assert!(
        text.contains("40"),
        "a 40-wide box was not described: {text}"
    );
    log_layout_tree(&tree);
}

#[test]
fn the_scene_and_summary_formatters_describe_an_empty_screen_without_panicking() {
    let tree = measured();
    let scene = RecordedRenderScene::default();

    let scene_text = format_render_scene(&scene);
    assert!(
        !scene_text.is_empty(),
        "an empty scene formatted to nothing"
    );

    let summary = format_screen_summary(&tree, &scene);
    assert!(
        summary.contains("SUMMARY"),
        "the summary lost its header: {summary}"
    );

    log_render_scene(&scene);
    log_screen_summary(&tree, &scene);
}

#[test]
fn the_modifier_chain_formatter_reports_how_many_nodes_it_walked() {
    let chain = cranpose_foundation::ModifierNodeChain::new();
    let text = format_modifier_chain(&chain, &[]);
    assert!(
        text.contains("MODIFIER CHAIN"),
        "the chain dump lost its header: {text}"
    );
    assert!(
        text.contains("Total nodes: 0"),
        "an empty chain was not described as empty: {text}"
    );
    log_modifier_chain(&chain, &[]);
}

#[test]
fn a_draw_scope_records_into_the_callers_buffer() {
    let mut recording = cranpose_ui_graphics::CommandRecording::default();
    let mut recorder = recording.record();
    recorder.reserve_shapes(64);
    recorder.finish();
    let capacity = recording.shape_capacity();

    command_draw_scope(Size::new(10.0, 10.0), &mut recording).finish();
    assert!(
        recording.shape_capacity() >= capacity,
        "the scope recorded into a buffer with less capacity than it was given"
    );
    assert!(
        recording.is_empty(),
        "a scope nobody drew into produced primitives"
    );
}

#[test]
fn a_zoom_state_starts_with_limits_that_admit_the_identity_scale() {
    run_test_composition(|| {
        let state = ZoomState::new();
        assert!(
            state.min_scale() <= 1.0 && state.max_scale() >= 1.0,
            "unzoomed content ({}..{}) does not fit its own limits",
            state.min_scale(),
            state.max_scale()
        );
        assert!(
            state.min_scale() > 0.0,
            "a minimum scale of zero would let content vanish"
        );
    });
}

// How many chains each of `set`'s modifiers writes while the log is on, off
// and on again.
fn logged_chains(set: &mut dyn FnMut(Option<bool>, Modifier)) -> [usize; 3] {
    let logged = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&logged);
    let _trace = install_modifier_chain_trace(move |_| {
        counter.fetch_add(1, Ordering::Relaxed);
    });
    let padded = || Modifier::empty().padding(1.0);
    let sized = || padded().size(Size::new(4.0, 2.0));
    [Some(true), Some(false), Some(true)].map(|on| {
        logged.store(0, Ordering::Relaxed);
        set(on, padded());
        set(None, sized());
        set(None, Modifier::empty());
        logged.load(Ordering::Relaxed)
    })
}

#[test]
fn a_node_logs_each_modifier_from_the_switch_on() {
    AppContext::new().enter(|| {
        let mut layout = LayoutNode::new_virtual();
        let of_layout = logged_chains(&mut |on, modifier| {
            if let Some(on) = on {
                layout.set_debug_modifiers(on);
                assert_eq!(layout.debug_modifiers_enabled(), on);
            }
            layout.set_modifier(modifier);
        });
        assert_eq!(of_layout, [3, 0, 3], "a layout node");

        let policy = |_: &mut SubcomposeMeasureScopeImpl<'_>, _: Constraints| {
            MeasureResult::new(Size::new(0.0, 0.0), Vec::new())
        };
        let mut subcompose = SubcomposeLayoutNode::new(Modifier::empty(), Rc::new(policy));
        let of_subcompose = logged_chains(&mut |on, modifier| {
            if let Some(on) = on {
                subcompose.set_debug_modifiers(on);
            }
            subcompose.set_modifier(modifier);
        });
        assert_eq!(of_subcompose, [3, 0, 3], "a subcompose node");
    });
}
