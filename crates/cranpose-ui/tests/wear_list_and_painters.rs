use cranpose_ui::{
    TextOverflow,
    round_scaling_list::CentreAnchor,
    run_test_composition,
    widgets::{image::Painter, wear::scaling_list::rememberWearScalingListState},
};
use cranpose_ui_graphics::ImageBitmap;

#[test]
fn a_fresh_scaling_list_has_no_rows_and_so_contains_none() {
    run_test_composition(|| {
        let state = rememberWearScalingListState(CentreAnchor::default());
        assert!(
            !state.contains_item(0),
            "a list that has measured nothing claimed to hold a row"
        );
        assert_eq!(state.visible_item_count(), 0);
    });
}

#[test]
fn a_scaling_list_reports_the_anchor_it_is_given() {
    run_test_composition(|| {
        let state = rememberWearScalingListState(CentreAnchor::default());
        assert_eq!(state.anchor(), CentreAnchor::default());

        let moved = CentreAnchor {
            index: 4,
            offset: 12.0,
        };
        state.set_anchor(moved);
        assert_eq!(state.anchor(), moved, "the anchor did not take");
    });
}

#[test]
fn an_animation_to_a_row_the_list_does_not_have_is_not_started() {
    run_test_composition(|| {
        let state = rememberWearScalingListState(CentreAnchor::default());
        state.animate_scroll_to_item(900, 0.0);
        assert_eq!(
            state.anchor(),
            CentreAnchor::default(),
            "the list moved towards a row it does not have"
        );
    });
}

#[test]
fn cancelling_an_animation_that_is_not_running_is_harmless() {
    run_test_composition(|| {
        let state = rememberWearScalingListState(CentreAnchor::default());
        state.cancel_scroll_animation();
        state.cancel_scroll_animation();
        assert_eq!(state.anchor(), CentreAnchor::default());
    });
}

#[test]
fn a_distance_of_zero_is_reported_for_the_anchored_row_itself() {
    run_test_composition(|| {
        let state = rememberWearScalingListState(CentreAnchor::default());
        assert_eq!(state.distance_to_item(0, 0.0), 0.0);
    });
}

#[test]
fn a_distance_ignores_an_offset_that_is_not_a_number() {
    run_test_composition(|| {
        let state = rememberWearScalingListState(CentreAnchor::default());
        assert_eq!(
            state.distance_to_item(0, f32::NAN),
            state.distance_to_item(0, 0.0)
        );
    });
}

fn one_pixel() -> ImageBitmap {
    ImageBitmap::from_rgba8(1, 1, vec![255, 0, 0, 255]).expect("a one-pixel bitmap")
}

#[test]
fn a_bitmap_painter_hands_back_the_bitmap_it_was_built_from() {
    let painter = Painter::from_bitmap(one_pixel());
    let bitmap = painter.as_bitmap().expect("the painter lost its bitmap");
    assert_eq!((bitmap.width(), bitmap.height()), (1, 1));
}

#[test]
fn a_region_painter_still_reports_the_atlas_it_samples() {
    let painter = Painter::from_bitmap_region(
        one_pixel(),
        cranpose_ui_graphics::Rect {
            x: 0.0,
            y: 0.0,
            width: 1.0,
            height: 1.0,
        },
        Default::default(),
    );
    assert!(
        painter.as_bitmap().is_some(),
        "a region painter reported no source bitmap"
    );
}

#[test]
fn scale_down_reports_its_floor_and_the_other_policies_report_none() {
    assert_eq!(
        TextOverflow::ScaleDown {
            min_font_size_sp: 8.0
        }
        .scale_down_min_font_size_sp(),
        Some(8.0)
    );
    assert_eq!(TextOverflow::Clip.scale_down_min_font_size_sp(), None);
    assert_eq!(TextOverflow::Ellipsis.scale_down_min_font_size_sp(), None);
}

#[test]
fn a_scale_down_floor_that_cannot_be_drawn_at_is_normalised_away() {
    for impossible in [0.0, -4.0, f32::NAN] {
        let floor = TextOverflow::ScaleDown {
            min_font_size_sp: impossible,
        }
        .scale_down_min_font_size_sp()
        .expect("scale-down always reports a floor");
        assert!(floor > 0.0, "a floor of {impossible} normalised to {floor}");
    }
}

#[test]
fn the_wear_widgets_compose_against_a_scaling_list_state() {
    use cranpose_ui::{
        Modifier, measure_layout,
        widgets::wear::{
            scroll_indicator::{ScrollIndicator, ScrollIndicatorSpec},
            switch_button::{SwitchButtonNode, SwitchButtonSpec, SwitchColors, SwitchGraphic},
        },
    };

    let composition = run_test_composition(|| {
        let state = rememberWearScalingListState(CentreAnchor::default());
        ScrollIndicator(Modifier::empty(), state, ScrollIndicatorSpec::default());
        SwitchButtonNode(
            Modifier::empty(),
            SwitchButtonSpec::default(),
            true,
            "Ring".to_string(),
            Some("Vibrate too".to_string()),
            || {},
        );
        SwitchGraphic(
            Modifier::empty(),
            SwitchButtonSpec::default(),
            SwitchColors::of(SwitchButtonSpec::default().colors, false),
        );
    });

    let root = composition.root().expect("a composed root");
    let handle = composition.runtime_handle();
    let applier = composition.applier_handle();
    applier.borrow().set_runtime_handle(handle);
    let measured = measure_layout(
        &applier,
        root,
        cranpose_ui_graphics::Size::new(400.0, 400.0),
    );
    applier.borrow().clear_runtime_handle();
    measured.expect("the wear screen measures");
}

#[test]
fn a_wear_button_composes_its_label() {
    use cranpose_ui::{
        Modifier,
        widgets::wear::button::{WearButton, WearButtonSpec},
    };

    run_test_composition(|| {
        WearButton(
            Modifier::empty(),
            WearButtonSpec::default(),
            "Ring".to_string(),
            None,
            || {},
        );
    });
}

#[test]
fn a_list_header_composes_its_label() {
    use cranpose_ui::{
        Modifier,
        widgets::wear::list_header::{ListHeader, ListHeaderSpec},
    };

    run_test_composition(|| {
        ListHeader(Modifier::empty(), ListHeaderSpec::default(), "Settings");
    });
}

#[test]
fn a_screen_scaffold_composes_its_content() {
    use std::{cell::Cell, rc::Rc};

    use cranpose_ui::{
        Modifier,
        widgets::wear::scaffold::{ScreenScaffold, ScreenScaffoldSpec},
    };

    let drawn = Rc::new(Cell::new(0usize));
    let counter = Rc::clone(&drawn);
    run_test_composition(move || {
        let counter = Rc::clone(&counter);
        let state = rememberWearScalingListState(CentreAnchor::default());
        ScreenScaffold(
            Modifier::empty(),
            state,
            ScreenScaffoldSpec::default(),
            move || counter.set(counter.get() + 1),
        );
    });
    assert_eq!(
        drawn.get(),
        1,
        "the screen scaffold did not compose its content"
    );
}

#[test]
fn a_switch_button_composes_without_a_secondary_label() {
    use cranpose_ui::{
        Modifier,
        widgets::wear::switch_button::{SwitchButton, SwitchButtonSpec},
    };

    let mut composition = run_test_composition(|| {
        SwitchButton(
            Modifier::empty(),
            SwitchButtonSpec::default(),
            false,
            "Ring".to_string(),
            None,
            |_next| {},
        );
    });
    let root = composition.root().expect("a composed root");
    let measured = composition.measure_layout(root, cranpose_ui_graphics::Size::new(400.0, 400.0));
    assert!(
        measured
            .expect("the switch row measures")
            .root_size()
            .height
            > 0.0,
        "a switch row with no secondary label must still measure a real height"
    );
}

#[test]
fn a_wear_scaling_lazy_column_subcomposes_its_rows_during_measurement() {
    use std::{cell::Cell, rc::Rc};

    use cranpose_ui::{
        Modifier, TextStyle, measure_layout,
        widgets::{
            text::Text,
            wear::scaling_list::{WearScalingLazyColumn, WearScalingLazyColumnSpec},
        },
    };

    let composed_rows = Rc::new(Cell::new(0usize));
    let counter = Rc::clone(&composed_rows);
    let composition = run_test_composition(move || {
        let counter = Rc::clone(&counter);
        let state = rememberWearScalingListState(CentreAnchor::default());
        WearScalingLazyColumn(
            Modifier::empty(),
            state,
            WearScalingLazyColumnSpec::default(),
            move |scope| {
                let counter = Rc::clone(&counter);
                scope.items(12, move |index| {
                    counter.set(counter.get() + 1);
                    Text(
                        format!("Row {index}"),
                        Modifier::empty(),
                        TextStyle::default(),
                    );
                });
            },
        );
    });
    let root = composition.root().expect("a composed root");
    let handle = composition.runtime_handle();
    let applier = composition.applier_handle();
    applier.borrow().set_runtime_handle(handle);
    measure_layout(
        &applier,
        root,
        cranpose_ui_graphics::Size::new(400.0, 400.0),
    )
    .expect("the wear scaling list measures");
    applier.borrow().clear_runtime_handle();
    assert!(
        composed_rows.get() > 0,
        "a wear scaling lazy column must subcompose at least its first visible rows"
    );
}

struct MeasuredWearList {
    composition: cranpose_ui::TestComposition,
    root: cranpose_core::NodeId,
    state: cranpose_ui::widgets::wear::WearScalingListState,
    viewport: f32,
}

impl MeasuredWearList {
    fn new(
        heights: Vec<f32>,
        spec: cranpose_ui::widgets::wear::WearScalingLazyColumnSpec,
        viewport: f32,
    ) -> Self {
        use std::{cell::RefCell, rc::Rc};

        use cranpose_ui::{
            LazyItems, Modifier, set_density,
            widgets::{Spacer, wear::WearScalingLazyColumn},
        };

        let captured = Rc::new(RefCell::new(None));
        let composition = run_test_composition({
            let captured = Rc::clone(&captured);
            move || {
                set_density(2.0);
                let state = rememberWearScalingListState(CentreAnchor::default());
                *captured.borrow_mut() = Some(state);
                let heights = heights.clone();
                WearScalingLazyColumn(
                    Modifier::empty().fill_max_size(),
                    state,
                    spec,
                    move |scope| {
                        scope.items(
                            LazyItems::new(heights.len()).key(|index: usize| index as u64),
                            move |index| {
                                Spacer(Modifier::empty().size_points(0.0, heights[index]));
                            },
                        );
                    },
                );
            }
        });
        let root = composition.root().expect("a composed list root");
        let state = (*captured.borrow()).expect("captured wear list state");
        let mut list = Self {
            composition,
            root,
            state,
            viewport,
        };
        list.layout();
        list
    }

    fn layout(&mut self) {
        self.composition
            .measure_layout(
                self.root,
                cranpose_ui_graphics::Size::new(self.viewport, self.viewport),
            )
            .expect("the wear list measures");
    }

    fn scroll_and_layout(&mut self, delta: f32) {
        self.state.scroll_by(delta);
        self.composition
            .process_invalid_scopes()
            .expect("scroll recomposition");
        self.layout();
    }
}

fn assert_bounded_indicator(geometry: cranpose_ui::round_scroll_indicator::IndicatorGeometry) {
    use cranpose_ui::round_scroll_indicator::{INDICATOR_MAX_THUMB, INDICATOR_MIN_THUMB};

    assert!(
        geometry.thumb.is_finite() && geometry.offset.is_finite(),
        "indicator geometry must be finite: {geometry:?}"
    );
    assert!(
        (INDICATOR_MIN_THUMB..=INDICATOR_MAX_THUMB).contains(&geometry.thumb),
        "thumb must stay inside Wear bounds: {geometry:?}"
    );
    assert!(
        geometry.offset >= 0.0 && geometry.offset + geometry.thumb <= 1.0 + 1e-6,
        "thumb offset must stay inside track 0..=1: {geometry:?}"
    );
}

#[test]
fn short_scaling_list_fitting_a_192dp_watch_shows_and_tracks_scroll_indicator() {
    use cranpose_ui::{
        DrawScope, PaddingValues,
        widgets::wear::{
            ScrollIndicatorSpec, WearScalingLazyColumnSpec, draw_scroll_indicator,
            indicator_for_scaling_list,
        },
    };
    use cranpose_ui_graphics::{CommandRecording, DrawScopeDefault, Size};

    let spec =
        WearScalingLazyColumnSpec::default().content_padding(PaddingValues::symmetric(18.0, 36.0));
    let mut list = MeasuredWearList::new(vec![48.0, 52.0, 52.0], spec, 192.0);
    let info = list.state.layout_info();
    assert!(
        info.content <= info.viewport,
        "header and two rows fit inside a 192dp watch: {info:?}"
    );
    assert!(
        info.travel() > 0.0,
        "a centring short list still travels between row centres: {info:?}"
    );

    let at_rest = indicator_for_scaling_list(&list.state)
        .expect("a scrollable short list must expose an indicator");
    assert_bounded_indicator(at_rest);

    let mut recording = CommandRecording::default();
    let mut scope = DrawScopeDefault::new(Size::new(192.0, 192.0), &mut recording);
    draw_scroll_indicator(&mut scope, at_rest, ScrollIndicatorSpec::default());
    assert!(
        !scope.into_primitives().is_empty(),
        "the short-list indicator must emit drawable primitives"
    );

    list.scroll_and_layout(-info.travel());
    let at_top = indicator_for_scaling_list(&list.state).expect("indicator at top");
    assert_bounded_indicator(at_top);
    assert_eq!(at_top.thumb, at_rest.thumb);
    assert!(
        at_top.offset < at_rest.offset,
        "scrolling up moves the thumb up: {at_top:?} vs {at_rest:?}"
    );

    list.scroll_and_layout(info.travel());
    let at_end = indicator_for_scaling_list(&list.state).expect("indicator at bottom");
    assert_bounded_indicator(at_end);
    assert_eq!(at_end.thumb, at_rest.thumb);
    assert!(
        at_end.offset > at_rest.offset,
        "scrolling down moves the thumb down: {at_end:?} vs {at_rest:?}"
    );
}

#[test]
fn short_unpadded_two_row_scaling_list_tracks_scroll_offset_without_freezing() {
    use cranpose_ui::{
        round_scroll_indicator::INDICATOR_MAX_THUMB,
        widgets::wear::{WearScalingLazyColumnSpec, indicator_for_scaling_list},
    };

    let mut list = MeasuredWearList::new(
        vec![52.0, 52.0],
        WearScalingLazyColumnSpec::default(),
        227.0,
    );
    let info = list.state.layout_info();
    assert!(info.content <= info.viewport, "{info:?}");
    assert!(info.travel() > 0.0, "{info:?}");

    let at_end = indicator_for_scaling_list(&list.state).expect("indicator at rest/end");
    assert_bounded_indicator(at_end);
    assert_eq!(at_end.thumb, INDICATOR_MAX_THUMB);
    assert!(
        (at_end.offset + at_end.thumb - 1.0).abs() < 1e-4,
        "at the bottom of travel the thumb sits at the bottom of the track: {at_end:?}"
    );

    list.scroll_and_layout(-info.travel() * 0.5);
    let at_mid = indicator_for_scaling_list(&list.state).expect("indicator at midpoint");
    assert_bounded_indicator(at_mid);
    assert_eq!(at_mid.thumb, at_end.thumb);
    assert!(
        at_mid.offset > 0.0 && at_mid.offset < at_end.offset,
        "midpoint must sit strictly between top and end: {at_mid:?} vs {at_end:?}"
    );

    list.scroll_and_layout(-info.travel());
    let at_top = indicator_for_scaling_list(&list.state).expect("indicator at top");
    assert_bounded_indicator(at_top);
    assert_eq!(at_top.thumb, at_end.thumb);
    assert!(
        at_top.offset < at_mid.offset && at_top.offset.abs() < 1e-4,
        "scrolling back to row 0 moves the thumb to the top: {at_top:?} vs {at_mid:?}"
    );
}

#[test]
fn unscrollable_scaling_lists_have_no_indicator() {
    use cranpose_ui::{
        PaddingValues,
        widgets::wear::{WearScalingLazyColumnSpec, indicator_for_scaling_list},
    };

    run_test_composition(|| {
        let unmeasured = rememberWearScalingListState(CentreAnchor::default());
        assert_eq!(
            indicator_for_scaling_list(&unmeasured),
            None,
            "an unmeasured list has zero viewport and no indicator"
        );
    });

    let spec =
        WearScalingLazyColumnSpec::default().content_padding(PaddingValues::symmetric(18.0, 34.0));
    for heights in [Vec::new(), vec![52.0], vec![320.0]] {
        let list = MeasuredWearList::new(heights.clone(), spec, 227.0);
        assert_eq!(
            list.state.layout_info().travel(),
            0.0,
            "rows {heights:?} cannot travel"
        );
        assert_eq!(
            indicator_for_scaling_list(&list.state),
            None,
            "non-scrollable rows {heights:?} must not show an indicator"
        );
    }
}

#[test]
fn long_scaling_list_indicator_remains_bounded_and_tracks_scroll() {
    use cranpose_ui::{
        PaddingValues,
        widgets::wear::{WearScalingLazyColumnSpec, indicator_for_scaling_list},
    };

    let mut heights = vec![48.0];
    heights.extend([52.0; 9]);
    let spec =
        WearScalingLazyColumnSpec::default().content_padding(PaddingValues::symmetric(18.0, 34.0));
    let mut list = MeasuredWearList::new(heights, spec, 227.0);
    let info = list.state.layout_info();
    assert!(info.content > info.viewport, "{info:?}");
    assert!(info.travel() > 0.0, "{info:?}");

    let at_rest = indicator_for_scaling_list(&list.state).expect("long list indicator");
    assert_bounded_indicator(at_rest);

    list.scroll_and_layout(info.travel());
    let at_end = indicator_for_scaling_list(&list.state).expect("long list indicator at end");
    assert_bounded_indicator(at_end);
    assert_eq!(at_end.thumb, at_rest.thumb);
    assert!(
        at_end.offset > at_rest.offset,
        "long list indicator tracks to end: {at_end:?} vs {at_rest:?}"
    );
}
