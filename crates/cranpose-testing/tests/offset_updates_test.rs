//! A node's offset moves it on the next layout whenever the offset or the
//! layout direction an offset follows changes, though nothing else about
//! the node's modifiers did.

use cranpose_core::MutableState;
use cranpose_testing::{ComposeTestRule, PlacedSemanticsNode};
use cranpose_ui::{
    Alignment, Box, BoxSpec, GraphicsLayer, LayoutDirection, Modifier, Point,
    ProvideLayoutDirection, Size,
};

fn tagged(modifier: Modifier) -> Modifier {
    modifier.semantics(|config| {
        config.content_description = Some("moved".to_string());
    })
}

fn left_of_moved(rule: &mut ComposeTestRule) -> f32 {
    let root: PlacedSemanticsNode = rule
        .placed_semantics(Size::new(200.0, 100.0))
        .expect("the content lays out")
        .expect("the content places something");
    root.flatten()
        .into_iter()
        .find(|node| node.label.as_deref() == Some("moved"))
        .expect("the moved box is placed")
        .layout_bounds
        .x
}

#[test]
fn a_changed_offset_moves_the_node() {
    let mut rule = ComposeTestRule::new();
    let x = MutableState::with_runtime(10.0f32, rule.runtime_handle());
    rule.set_content(move || {
        Box(
            Modifier::empty().size(Size::new(200.0, 100.0)),
            BoxSpec::default(),
            move || {
                Box(
                    tagged(
                        Modifier::empty()
                            .offset(x.get(), 0.0)
                            .size(Size::new(20.0, 20.0)),
                    ),
                    BoxSpec::default(),
                    || {},
                );
            },
        );
    })
    .expect("the content composes");
    assert_eq!(left_of_moved(&mut rule), 10.0);
    x.set(35.0);
    assert_eq!(
        left_of_moved(&mut rule),
        35.0,
        "the node follows its new offset"
    );
}

#[test]
fn an_offset_follows_a_changed_layout_direction() {
    let mut rule = ComposeTestRule::new();
    let direction = MutableState::with_runtime(LayoutDirection::Ltr, rule.runtime_handle());
    rule.set_content(move || {
        ProvideLayoutDirection(direction.get(), || {
            Box(
                Modifier::empty().size(Size::new(200.0, 100.0)),
                BoxSpec::default(),
                || {
                    Box(
                        tagged(
                            Modifier::empty()
                                .offset(10.0, 0.0)
                                .size(Size::new(20.0, 20.0)),
                        ),
                        BoxSpec::default(),
                        || {},
                    );
                },
            );
        });
    })
    .expect("the content composes");
    let ltr = left_of_moved(&mut rule);
    direction.set(LayoutDirection::Rtl);
    let rtl = left_of_moved(&mut rule);
    assert_eq!(
        ltr, 10.0,
        "left to right, the offset moves the box right of the start"
    );
    assert_eq!(
        rtl,
        200.0 - 20.0 - 10.0,
        "right to left, it moves it left of the end"
    );
}

#[test]
fn a_changed_fractional_offset_moves_the_node_by_its_new_fraction() {
    let mut rule = ComposeTestRule::new();
    let fraction = MutableState::with_runtime(0.5f32, rule.runtime_handle());
    rule.set_content(move || {
        Box(
            Modifier::empty().size(Size::new(200.0, 100.0)),
            BoxSpec::default(),
            move || {
                Box(
                    Modifier::empty()
                        .offset_fraction(fraction.get(), 0.0)
                        .size(Size::new(20.0, 20.0)),
                    BoxSpec::default(),
                    || {
                        Box(
                            tagged(Modifier::empty().size(Size::new(5.0, 5.0))),
                            BoxSpec::default(),
                            || {},
                        );
                    },
                );
            },
        );
    })
    .expect("the content composes");
    assert_eq!(left_of_moved(&mut rule), 10.0, "half of the 20 wide box");
    fraction.set(1.5);
    assert_eq!(
        left_of_moved(&mut rule),
        30.0,
        "the content follows the new fraction of its own width"
    );
}

#[test]
fn offset_with_moves_placed_semantics_bounds_and_follows_state_and_rtl() {
    let mut rule = ComposeTestRule::new();
    let x = MutableState::with_runtime(10.0f32, rule.runtime_handle());
    let direction = MutableState::with_runtime(LayoutDirection::Ltr, rule.runtime_handle());
    rule.set_content(move || {
        ProvideLayoutDirection(direction.get(), move || {
            Box(
                Modifier::empty().size(Size::new(200.0, 100.0)),
                BoxSpec::default(),
                move || {
                    Box(
                        Modifier::empty()
                            .offset_with(move || Point::new(x.get(), 6.0))
                            .test_tag("lam")
                            .size(Size::new(28.0, 16.0)),
                        BoxSpec::default(),
                        || {},
                    );
                },
            );
        });
    })
    .expect("the content composes");

    let node = |rule: &mut ComposeTestRule| {
        rule.placed_semantics(Size::new(200.0, 100.0))
            .expect("layout")
            .expect("placed")
            .find_by_tag("lam")
            .expect("lam node")
            .layout_bounds
    };

    let b0 = node(&mut rule);
    assert_eq!((b0.x, b0.y, b0.width, b0.height), (10.0, 6.0, 28.0, 16.0));

    x.set(24.0);
    let b1 = node(&mut rule);
    assert_eq!((b1.x, b1.y), (24.0, 6.0));

    direction.set(LayoutDirection::Rtl);
    let b2 = node(&mut rule);
    assert_eq!(
        (b2.x, b2.y),
        (200.0 - 28.0 - 24.0, 6.0),
        "RTL mirrors offset_with horizontally"
    );
}

#[test]
fn child_inside_rotated_graphics_layer_reports_transformed_position() {
    let mut rule = ComposeTestRule::new();
    rule.set_content(|| {
        Box(
            Modifier::empty().size(Size::new(200.0, 100.0)),
            BoxSpec::default(),
            || {
                Box(
                    Modifier::empty()
                        .test_tag("parent")
                        .graphics_layer_value(GraphicsLayer {
                            rotation_z: 10.0,
                            ..GraphicsLayer::DEFAULT
                        })
                        .size(Size::new(96.0, 28.0)),
                    BoxSpec::new().content_alignment(Alignment::CENTER),
                    || {
                        Box(
                            Modifier::empty()
                                .test_tag("child")
                                .graphics_layer_value(GraphicsLayer {
                                    rotation_z: -10.0,
                                    ..GraphicsLayer::DEFAULT
                                })
                                .size(Size::new(64.0, 16.0)),
                            BoxSpec::default(),
                            || {},
                        );
                    },
                );
            },
        );
    })
    .expect("the content composes");

    let root = rule
        .placed_semantics(Size::new(200.0, 100.0))
        .expect("layout")
        .expect("placed");
    let parent = root.find_by_tag("parent").expect("parent").layout_bounds;
    assert_eq!(
        (parent.x, parent.y, parent.width, parent.height),
        (0.0, 0.0, 96.0, 28.0)
    );

    // Child top-left in parent space is (16, 6), relative to parent center (48, 14) is (-32, -8).
    // Rotating (-32, -8) by +10 deg around (48, 14) yields ~(17.875, 0.565).
    let child = root.find_by_tag("child").expect("child").layout_bounds;
    let rad = 10.0_f32.to_radians();
    let expected_x = 48.0 + (-32.0 * rad.cos() - (-8.0) * rad.sin());
    let expected_y = 14.0 + (-32.0 * rad.sin() + (-8.0) * rad.cos());
    assert!(
        (child.x - expected_x).abs() < 0.05 && (child.y - expected_y).abs() < 0.05,
        "expected ({expected_x:.3}, {expected_y:.3}), got ({:.3}, {:.3})",
        child.x,
        child.y
    );
    assert_eq!((child.width, child.height), (64.0, 16.0));
}
