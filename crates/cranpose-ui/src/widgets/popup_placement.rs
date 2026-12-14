//! Shared popup placement routine: flips and clamps a popup relative to its
//! anchor inside the viewport's safe area.

use cranpose_ui_graphics::{EdgeInsets, Point, Rect, Size};

use crate::{local_safe_area_insets, widgets::local_popup_viewport};

/// Usable rectangle inside a popup viewport after applying safe-area insets
/// and screen margins.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PopupArea {
    /// Usable bounds inside the viewport, in logical pixels.
    pub bounds: Rect,
    /// Vertical midpoint of the full viewport, in logical pixels.
    pub vertical_middle: f32,
}

impl PopupArea {
    /// Builds a usable area from `viewport`, safe-area `insets`, and an inner
    /// screen `margin`. Returns `None` until the viewport has positive size.
    pub fn from_viewport(viewport: Size, insets: EdgeInsets, margin: f32) -> Option<Self> {
        (viewport.width > 0.0 && viewport.height > 0.0).then_some(Self {
            bounds: Rect {
                x: insets.left + margin,
                y: insets.top + margin,
                width: viewport.width - insets.left - insets.right - 2.0 * margin,
                height: viewport.height - insets.top - insets.bottom - 2.0 * margin,
            },
            vertical_middle: viewport.height * 0.5,
        })
    }

    /// Builds a usable area directly from explicit `bounds`.
    pub fn from_bounds(bounds: Rect) -> Self {
        Self {
            bounds,
            vertical_middle: bounds.y + bounds.height * 0.5,
        }
    }

    /// Reads the current popup viewport and safe-area insets with `margin`.
    pub fn current(margin: f32) -> Option<Self> {
        let viewport = local_popup_viewport().current().get();
        let insets = local_safe_area_insets().current();
        Self::from_viewport(viewport, insets, margin)
    }

    /// Moves a span of length `extent` starting at `start` inside `low..high`,
    /// pinning to `low` when `extent` exceeds the available range.
    pub fn fit_span(start: f32, extent: f32, low: f32, high: f32) -> f32 {
        if high - low < extent {
            low
        } else {
            start.clamp(low, high - extent)
        }
    }

    /// Clamps a horizontal coordinate of length `width` inside this area.
    pub fn fit_x(self, x: f32, width: f32) -> f32 {
        Self::fit_span(x, width, self.bounds.x, self.bounds.x + self.bounds.width)
    }

    /// Clamps a vertical coordinate of length `height` inside this area.
    pub fn fit_y(self, y: f32, height: f32) -> f32 {
        Self::fit_span(y, height, self.bounds.y, self.bounds.y + self.bounds.height)
    }

    /// Clamps `rect` inside this area on both axes.
    pub fn fit_rect(self, rect: Rect) -> Rect {
        Rect {
            x: self.fit_x(rect.x, rect.width),
            y: self.fit_y(rect.y, rect.height),
            ..rect
        }
    }

    /// Available space between `anchor` and the matching edge of this area.
    pub fn room(self, anchor: Rect, side: PopupSide) -> f32 {
        match side {
            PopupSide::Above => anchor.y - self.bounds.y,
            PopupSide::Below => (self.bounds.y + self.bounds.height) - (anchor.y + anchor.height),
            PopupSide::Left => anchor.x - self.bounds.x,
            PopupSide::Right => (self.bounds.x + self.bounds.width) - (anchor.x + anchor.width),
        }
    }

    fn fits_candidate(self, anchor: Rect, size: Size, candidate: PopupCandidate) -> bool {
        let extent = match candidate.side {
            PopupSide::Above | PopupSide::Below => size.height,
            PopupSide::Left | PopupSide::Right => size.width,
        };
        self.room(anchor, candidate.side) >= extent + candidate.gap
    }
}

/// Side of an anchor rectangle where a popup can stand.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PopupSide {
    /// Directly above the anchor.
    Above,
    /// Directly below the anchor.
    Below,
    /// To the left of the anchor.
    Left,
    /// To the right of the anchor.
    Right,
}

/// One candidate side and gap in a popup's fallback order.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PopupCandidate {
    /// Side of the anchor to evaluate.
    pub side: PopupSide,
    /// Distance between the anchor edge and the popup edge, in logical pixels.
    pub gap: f32,
}

impl PopupCandidate {
    /// Creates a candidate on `side` separated by `gap`.
    pub const fn new(side: PopupSide, gap: f32) -> Self {
        Self { side, gap }
    }

    /// Candidate placed above the anchor separated by `gap`.
    pub const fn above(gap: f32) -> Self {
        Self::new(PopupSide::Above, gap)
    }

    /// Candidate placed below the anchor separated by `gap`.
    pub const fn below(gap: f32) -> Self {
        Self::new(PopupSide::Below, gap)
    }

    /// Candidate placed to the left of the anchor separated by `gap`.
    pub const fn left(gap: f32) -> Self {
        Self::new(PopupSide::Left, gap)
    }

    /// Candidate placed to the right of the anchor separated by `gap`.
    pub const fn right(gap: f32) -> Self {
        Self::new(PopupSide::Right, gap)
    }
}

/// Alignment along the axis perpendicular to the chosen side.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PopupCrossAlign {
    /// Center on the anchor and clamp inside the usable area.
    Center,
    /// Center on the anchor when it fits inside the area, otherwise align with
    /// the anchor edge on the overflowing side before clamping.
    CenterOrAnchorEdge,
}

/// Which axes are clamped inside the usable area after picking a side.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PopupClamp {
    /// Always clamp both axes inside the usable area.
    BothAxes,
    /// Clamp only the cross axis perpendicular to the chosen side.
    CrossAxisOnly,
    /// Clamp the cross axis always, and also clamp the primary axis when no
    /// candidate fit and the fallback side was used.
    CrossAxisAndFallback,
}

/// Rules for placing a popup beside an anchor rectangle.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AnchorPlacement<'a> {
    /// Ordered candidate sides; the first candidate that fits wins.
    pub candidates: &'a [PopupCandidate],
    /// Side used when no candidate fits inside the usable area.
    pub fallback: PopupCandidate,
    /// Alignment along the cross axis.
    pub cross_align: PopupCrossAlign,
    /// Clamping policy inside the usable area.
    pub clamp: PopupClamp,
}

/// Final popup bounds and the chosen side relative to its anchor.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlacedPopup {
    /// Popup bounds in window coordinates.
    pub bounds: Rect,
    /// Side of the anchor chosen for the popup.
    pub side: PopupSide,
}

/// Places a popup of `size` beside `anchor` inside `area`, trying
/// `spec.candidates` in order and falling back to `spec.fallback` when none fits.
pub fn place_beside_anchor(
    anchor: Rect,
    size: Size,
    area: Option<PopupArea>,
    spec: AnchorPlacement<'_>,
) -> PlacedPopup {
    let (chosen, fell_back) = match area {
        Some(area) => spec
            .candidates
            .iter()
            .copied()
            .find(|candidate| area.fits_candidate(anchor, size, *candidate))
            .map_or((spec.fallback, true), |candidate| (candidate, false)),
        None => (
            spec.candidates.first().copied().unwrap_or(spec.fallback),
            false,
        ),
    };
    let clamp_primary = match spec.clamp {
        PopupClamp::BothAxes => true,
        PopupClamp::CrossAxisOnly => false,
        PopupClamp::CrossAxisAndFallback => fell_back,
    };
    let (x, y) = match chosen.side {
        PopupSide::Above | PopupSide::Below => {
            let raw_x = align_cross(
                anchor.x,
                anchor.width,
                size.width,
                area.map(|area| (area.bounds.x, area.bounds.x + area.bounds.width)),
                spec.cross_align,
            );
            let x = area.map_or(raw_x, |area| area.fit_x(raw_x, size.width));
            let raw_y = if chosen.side == PopupSide::Above {
                anchor.y - chosen.gap - size.height
            } else {
                anchor.y + anchor.height + chosen.gap
            };
            let y = if clamp_primary {
                area.map_or(raw_y, |area| area.fit_y(raw_y, size.height))
            } else {
                raw_y
            };
            (x, y)
        }
        PopupSide::Left | PopupSide::Right => {
            let raw_y = align_cross(
                anchor.y,
                anchor.height,
                size.height,
                area.map(|area| (area.bounds.y, area.bounds.y + area.bounds.height)),
                spec.cross_align,
            );
            let y = area.map_or(raw_y, |area| area.fit_y(raw_y, size.height));
            let raw_x = if chosen.side == PopupSide::Left {
                anchor.x - chosen.gap - size.width
            } else {
                anchor.x + anchor.width + chosen.gap
            };
            let x = if clamp_primary {
                area.map_or(raw_x, |area| area.fit_x(raw_x, size.width))
            } else {
                raw_x
            };
            (x, y)
        }
    };
    PlacedPopup {
        bounds: Rect {
            x,
            y,
            width: size.width,
            height: size.height,
        },
        side: chosen.side,
    }
}

/// Places a popup over `anchor`, opening downward from its top edge or upward
/// from its bottom edge when the anchor's midpoint lies below the viewport
/// midpoint, centered horizontally and clamped on the horizontal axis.
pub fn place_over_anchor(anchor: Rect, size: Size, area: Option<PopupArea>) -> PlacedPopup {
    let opens_up = area.is_some_and(|area| anchor.y + anchor.height * 0.5 > area.vertical_middle);
    let top = if opens_up {
        anchor.y + anchor.height - size.height
    } else {
        anchor.y
    };
    let centred = anchor.x + (anchor.width - size.width) * 0.5;
    let x = area.map_or(centred, |area| area.fit_x(centred, size.width));
    PlacedPopup {
        bounds: Rect {
            x,
            y: top,
            width: size.width,
            height: size.height,
        },
        side: if opens_up {
            PopupSide::Above
        } else {
            PopupSide::Below
        },
    }
}

/// Places a popup with a corner at `point`, opening down and to the right, or
/// flipping up or left where `area` has no room, then clamping inside `area`.
pub fn place_at_point(point: Point, size: Size, area: Option<PopupArea>) -> PlacedPopup {
    let Some(area) = area else {
        return PlacedPopup {
            bounds: Rect {
                x: point.x,
                y: point.y,
                width: size.width,
                height: size.height,
            },
            side: PopupSide::Below,
        };
    };
    let anchor = Rect {
        x: point.x,
        y: point.y,
        width: 0.0,
        height: 0.0,
    };
    let flips_left = area.room(anchor, PopupSide::Right) < size.width
        && area.room(anchor, PopupSide::Left) >= size.width;
    let flips_up = area.room(anchor, PopupSide::Below) < size.height
        && area.room(anchor, PopupSide::Above) >= size.height;
    let left = if flips_left {
        point.x - size.width
    } else {
        point.x
    };
    let top = if flips_up {
        point.y - size.height
    } else {
        point.y
    };
    PlacedPopup {
        bounds: area.fit_rect(Rect {
            x: left,
            y: top,
            width: size.width,
            height: size.height,
        }),
        side: if flips_up {
            PopupSide::Above
        } else {
            PopupSide::Below
        },
    }
}

fn align_cross(
    anchor_start: f32,
    anchor_extent: f32,
    popup_extent: f32,
    limits: Option<(f32, f32)>,
    cross_align: PopupCrossAlign,
) -> f32 {
    let centred = anchor_start + (anchor_extent - popup_extent) * 0.5;
    if cross_align == PopupCrossAlign::Center {
        return centred;
    }
    let Some((low, high)) = limits else {
        return centred;
    };
    if centred < low {
        anchor_start
    } else if centred + popup_extent > high {
        anchor_start + anchor_extent - popup_extent
    } else {
        centred
    }
}
