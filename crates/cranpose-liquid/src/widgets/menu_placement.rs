// Where a menu stands against its anchor, which side it grows toward, the
// order of its rows and the shape its morph starts from.

use cranpose_ui::widgets::{
    AnchorPlacement, PopupArea, PopupCandidate, PopupClamp, PopupCrossAlign, PopupSide,
    place_at_point, place_beside_anchor, place_over_anchor,
};
use cranpose_ui_graphics::{Point, Rect, Size};

use super::menu_growth::MenuGrowth;

// Menus and lifted previews keep this far inside the safe area.
const MARGIN: f32 = 16.0;
// A menu beside its anchor grows out of a capsule this wide and tall at its
// edge that faces the anchor.
const BESIDE_SOURCE: f32 = 44.0;

/// Where a [`super::LiquidMenu`] stands against its anchor.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum LiquidMenuPlacement {
    /// Over the anchor, which the menu grows out of: the iOS pull-down menu.
    /// It opens down from the anchor's top edge, or up from its bottom edge
    /// when the anchor sits in the lower half of the viewport, and lists its
    /// rows from that edge.
    #[default]
    OverAnchor,
    /// `gap` points below the anchor, or above it when the safe area has no
    /// room below: the iOS context menu beside its lifted preview. The menu
    /// centres on the anchor when it fits, or else lines up with the anchor's
    /// edge on the side that has no room. Its rows keep their order.
    BesideAnchor {
        /// The space between the anchor and the menu, in points.
        gap: f32,
    },
    /// With a corner at the anchor's top-left point: the menu that a
    /// secondary click opens at the pointer, as macOS and iPadOS do. It opens
    /// down and to the right of the point, or up or to the left where the
    /// safe area has no room. Its rows keep their order.
    AtPoint,
}

/// The order in which a [`super::LiquidMenu`] lists its rows.
///
/// SwiftUI's `MenuOrder`; UIKit's `UIContextMenuConfiguration.ElementOrder`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LiquidMenuOrder {
    /// The first row stands closest to the control that opened the menu, so a
    /// menu that opens up lists its rows from the bottom.
    #[default]
    Priority,
    /// The first row stands on top.
    Fixed,
}

// Where menus and lifted previews may stand in the popup viewport.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct MenuArea(PopupArea);

impl MenuArea {
    // The area of the popup viewport, once the host has measured it.
    pub(super) fn current() -> Option<Self> {
        PopupArea::current(MARGIN).map(Self)
    }

    // Where `rect` stands once moved inside the area, at the area's start
    // on an axis where it does not fit.
    pub(super) fn fit(self, rect: Rect) -> Rect {
        self.0.fit_rect(rect)
    }
}

// The way in which the sections of a menu and their rows list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RowDirection {
    Down,
    Up,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct MenuPlacement {
    pub(super) bounds: Rect,
    // The menu grows from its bottom edge.
    pub(super) grows_up: bool,
    pub(super) rows: RowDirection,
    // The rectangle the morph starts from, in window coordinates.
    pub(super) source: Rect,
}

impl LiquidMenuPlacement {
    // How the menu opens there: a context menu grows as a whole.
    pub(super) fn growth(self) -> MenuGrowth {
        match self {
            Self::OverAnchor => MenuGrowth::Morph,
            Self::BesideAnchor { .. } | Self::AtPoint => MenuGrowth::Whole,
        }
    }

    pub(super) fn place(
        self,
        anchor: Rect,
        area: Option<MenuArea>,
        order: LiquidMenuOrder,
        Size { width, height }: Size,
    ) -> MenuPlacement {
        let popup_area = area.map(|area| area.0);
        let width = popup_area.map_or(width, |area| width.min(area.bounds.width.max(1.0)));
        let size = Size { width, height };
        match self {
            Self::OverAnchor => {
                let placed = place_over_anchor(anchor, size, popup_area);
                let opens_up = placed.side == PopupSide::Above;
                MenuPlacement {
                    bounds: placed.bounds,
                    grows_up: opens_up,
                    rows: if opens_up && order == LiquidMenuOrder::Priority {
                        RowDirection::Up
                    } else {
                        RowDirection::Down
                    },
                    source: anchor,
                }
            }
            Self::BesideAnchor { gap } => {
                let placed = place_beside_anchor(
                    anchor,
                    size,
                    popup_area,
                    AnchorPlacement {
                        candidates: &[PopupCandidate::below(gap), PopupCandidate::above(gap)],
                        fallback: PopupCandidate::below(gap),
                        cross_align: PopupCrossAlign::CenterOrAnchorEdge,
                        clamp: PopupClamp::BothAxes,
                    },
                );
                let grows_up = placed.side == PopupSide::Above;
                let edge = if grows_up {
                    placed.bounds.y + height
                } else {
                    placed.bounds.y
                };
                MenuPlacement {
                    bounds: placed.bounds,
                    grows_up,
                    rows: RowDirection::Down,
                    source: Rect {
                        x: placed.bounds.x + (width - BESIDE_SOURCE) * 0.5,
                        y: edge - BESIDE_SOURCE * 0.5,
                        width: BESIDE_SOURCE,
                        height: BESIDE_SOURCE,
                    },
                }
            }
            Self::AtPoint => {
                let placed = place_at_point(Point::new(anchor.x, anchor.y), size, popup_area);
                MenuPlacement {
                    bounds: placed.bounds,
                    grows_up: placed.side == PopupSide::Above,
                    rows: RowDirection::Down,
                    source: Rect {
                        x: anchor.x - BESIDE_SOURCE * 0.5,
                        y: anchor.y - BESIDE_SOURCE * 0.5,
                        width: BESIDE_SOURCE,
                        height: BESIDE_SOURCE,
                    },
                }
            }
        }
    }
}
