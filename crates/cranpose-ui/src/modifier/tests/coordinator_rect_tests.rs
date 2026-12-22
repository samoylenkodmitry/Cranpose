use super::*;

const NODE: Size = Size {
    width: 50.0,
    height: 40.0,
};

#[test]
fn an_unplaced_coordinator_draws_inside_the_padding_before_it() {
    let parts = crate::widgets::nodes::OwnedParts::empty_policy();
    let coordinator = CoordinatorRect::new(Some(parts.handle()), 1, EdgeInsets::uniform(3.0));
    assert_eq!(
        coordinator.rect(NODE),
        Rect {
            x: 3.0,
            y: 3.0,
            width: 44.0,
            height: 34.0,
        }
    );
    assert_eq!(coordinator.insets(NODE), EdgeInsets::uniform(3.0));
    assert_eq!(coordinator.origin(), Point { x: 3.0, y: 3.0 });
}

#[test]
fn a_default_coordinator_fills_its_node() {
    let coordinator = CoordinatorRect::default();
    assert_eq!(coordinator.insets(NODE), EdgeInsets::default());
    assert_eq!(coordinator.origin(), Point::default());
}

#[test]
fn symmetric_and_asymmetric_fallback_padding_preserve_insets() {
    let parts = crate::widgets::nodes::OwnedParts::empty_policy();
    let symmetric = CoordinatorRect::new(Some(parts.handle()), 1, EdgeInsets::symmetric(4.0, 2.0));
    assert_eq!(symmetric.insets(NODE), EdgeInsets::symmetric(4.0, 2.0));
    assert_eq!(symmetric.origin(), Point { x: 4.0, y: 2.0 });

    let horizontal_insets = EdgeInsets {
        left: 3.0,
        top: 1.0,
        right: 1.0,
        bottom: 1.0,
    };
    let horizontal = CoordinatorRect::new(Some(parts.handle()), 1, horizontal_insets);
    assert_eq!(horizontal.insets(NODE), horizontal_insets);
    assert_eq!(horizontal.origin(), Point { x: 3.0, y: 1.0 });

    let vertical_insets = EdgeInsets {
        left: 2.0,
        top: 1.0,
        right: 2.0,
        bottom: 5.0,
    };
    let vertical = CoordinatorRect::new(Some(parts.handle()), 1, vertical_insets);
    assert_eq!(vertical.insets(NODE), vertical_insets);
    assert_eq!(vertical.origin(), Point { x: 2.0, y: 1.0 });

    let asymmetric_insets = EdgeInsets {
        left: 1.0,
        top: 2.0,
        right: 3.0,
        bottom: 4.0,
    };
    let asymmetric = CoordinatorRect::new(Some(parts.handle()), 1, asymmetric_insets);
    assert_eq!(asymmetric.insets(NODE), asymmetric_insets);
    assert_eq!(asymmetric.origin(), Point { x: 1.0, y: 2.0 });
    assert!(!symmetric.same_as(&asymmetric));
    assert!(!horizontal.same_as(&vertical));
}
