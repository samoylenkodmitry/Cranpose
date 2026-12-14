use cranpose_ui::widgets::{
    AnchorPlacement, PopupArea, PopupCandidate, PopupClamp, PopupCrossAlign, PopupSide,
    place_at_point, place_beside_anchor, place_over_anchor,
};
use cranpose_ui_graphics::{EdgeInsets, Point, Rect, Size};

#[test]
fn place_beside_anchor_flips_and_clamps_in_candidate_order() {
    let area = PopupArea::from_viewport(
        Size::new(300.0, 200.0),
        EdgeInsets::from_components(0.0, 20.0, 0.0, 10.0),
        10.0,
    )
    .expect("positive viewport yields area");
    // Usable area is x: 10..290, y: 30..180.
    let anchor = Rect {
        x: 240.0,
        y: 130.0,
        width: 40.0,
        height: 30.0,
    };
    let placed = place_beside_anchor(
        anchor,
        Size::new(120.0, 60.0),
        Some(area),
        AnchorPlacement {
            candidates: &[PopupCandidate::below(8.0), PopupCandidate::above(8.0)],
            fallback: PopupCandidate::below(8.0),
            cross_align: PopupCrossAlign::CenterOrAnchorEdge,
            clamp: PopupClamp::BothAxes,
        },
    );
    assert_eq!(
        placed.side,
        PopupSide::Above,
        "menu must flip above anchor when room below overflows safe area"
    );
    assert_eq!(
        placed.bounds.y,
        130.0 - 8.0 - 60.0,
        "flipped popup must sit gap points above anchor"
    );
    assert_eq!(
        placed.bounds.x,
        anchor.x + anchor.width - 120.0,
        "CenterOrAnchorEdge aligns with anchor right edge when centering overflows"
    );
}

fn place_tooltip(anchor: Rect, area: PopupArea) -> cranpose_ui::widgets::PlacedPopup {
    place_beside_anchor(
        anchor,
        Size::new(90.0, 30.0),
        Some(area),
        AnchorPlacement {
            candidates: &[
                PopupCandidate::above(4.0),
                PopupCandidate::below(24.0),
                PopupCandidate::left(4.0),
            ],
            fallback: PopupCandidate::right(24.0),
            cross_align: PopupCrossAlign::Center,
            clamp: PopupClamp::CrossAxisAndFallback,
        },
    )
}

#[test]
fn place_beside_anchor_clamps_fallback_when_no_candidate_fits() {
    let area = PopupArea::from_viewport(Size::new(200.0, 80.0), EdgeInsets::default(), 8.0)
        .expect("positive viewport yields area");
    let anchor = Rect {
        x: 150.0,
        y: 10.0,
        width: 40.0,
        height: 48.0,
    };
    let placed = place_tooltip(anchor, area);
    assert_eq!(
        placed.side,
        PopupSide::Left,
        "tooltip falls back to left when neither above nor below fits"
    );
    assert_eq!(
        placed.bounds.x,
        anchor.x - 4.0 - 90.0,
        "left placement sits gap points left of anchor"
    );
    assert!(
        placed.bounds.y >= area.bounds.y
            && placed.bounds.y + placed.bounds.height <= area.bounds.y + area.bounds.height,
        "cross axis must stay inside safe area: {:?}",
        placed.bounds
    );

    // Narrow viewport where even Left cannot fit triggers clamped Right fallback.
    let tight = PopupArea::from_viewport(Size::new(110.0, 80.0), EdgeInsets::default(), 8.0)
        .expect("positive viewport yields area");
    let tight_anchor = Rect {
        x: 30.0,
        y: 16.0,
        width: 40.0,
        height: 48.0,
    };
    let fallback = place_tooltip(tight_anchor, tight);
    assert_eq!(
        fallback.side,
        PopupSide::Right,
        "when no candidate fits, fallback side is selected"
    );
    assert_eq!(
        fallback.bounds.x,
        tight.bounds.x + tight.bounds.width - 90.0,
        "CrossAxisAndFallback clamps the fallback primary axis inside the safe area"
    );
}

#[test]
fn place_over_anchor_and_place_at_point_flip_within_safe_area() {
    let area = PopupArea::from_viewport(Size::new(320.0, 240.0), EdgeInsets::default(), 16.0)
        .expect("positive viewport yields area");

    let low_anchor = Rect {
        x: 260.0,
        y: 180.0,
        width: 40.0,
        height: 36.0,
    };
    let over = place_over_anchor(low_anchor, Size::new(140.0, 100.0), Some(area));
    assert_eq!(
        over.side,
        PopupSide::Above,
        "anchor in lower half opens upward over anchor"
    );
    assert_eq!(
        over.bounds.y,
        low_anchor.y + low_anchor.height - 100.0,
        "upward over-anchor aligns bottom edges"
    );
    assert_eq!(
        over.bounds.x,
        area.bounds.x + area.bounds.width - 140.0,
        "horizontal axis clamps inside safe area"
    );

    let corner = place_at_point(Point::new(290.0, 210.0), Size::new(120.0, 80.0), Some(area));
    assert_eq!(
        corner.side,
        PopupSide::Above,
        "at-point flips upward when below overflows safe area"
    );
    assert_eq!(
        corner.bounds.x,
        290.0 - 120.0,
        "at-point flips left when right overflows safe area"
    );
    assert_eq!(
        corner.bounds.y,
        210.0 - 80.0,
        "at-point aligns bottom edge to pointer when flipped up"
    );
}
