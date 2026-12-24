use std::rc::Rc;

use cranpose_animation::{animate_float_as_state_with_initial, spring};
use cranpose_core::{SideEffect, State, derivedStateOf, rememberMutableStateOf};
use cranpose_macros::composable;
use cranpose_ui::{
    Modifier, Rect, Size,
    widgets::{
        AnchorPlacement, Box, BoxSpec, DialogSpec, DialogWithScrim, DismissReason, PopupArea,
        PopupCandidate, PopupClamp, PopupCrossAlign, PopupSide, local_popup_viewport,
        place_beside_anchor,
    },
    window_insets,
};
use cranpose_ui_graphics::{Color, EdgeInsets, GraphicsLayer, Point, TransformOrigin};
use cranpose_ui_layout::Alignment;

use super::alert_dialog;
use crate::{
    glass_morph::{GlassMorph, GlassTail, GlassTailEdge},
    material::{Glass, GlassDynamics, GlassShadow, LiquidModifierExt},
    theme::liquid_colors,
};

// The iOS 27 popover, measured on the simulator at 3x: a card with corners
// of 34 points and a tail 13 points high, its tip rounded by 8/3 points and its
// base joined to the card by arcs of 25/3 points.
// The card sits beside a control when it fits there, centred on it, else
// above it, else below it.
const CARD_RADIUS: f32 = 34.0;
const TAIL_HEIGHT: f32 = 13.0;
const TAIL_TIP_RADIUS: f32 = 8.0 / 3.0;
const TAIL_BASE_RADIUS: f32 = 25.0 / 3.0;
// The space the card keeps from the window's safe edges.
const EDGE: f32 = 8.0;
// The card grows from the tip of its tail and shrinks back into it, as opaque
// as it is large. Both springs answer in 0.35 seconds.
const MOTION_STIFFNESS: f32 = 322.3;
const OPENING_DAMPING: f32 = 0.8;
const CLOSING_DAMPING: f32 = 0.9;

/// Shows `content` on a glass card while `presented`, with a tail that
/// points at `anchor_content`. The card sits beside the anchor when it fits
/// there, centred on it, else above it, else below it. A tap outside the
/// card or the back gesture calls `on_dismiss_request`. The card grows from the
/// tip of its tail and shrinks back into it.
///
/// SwiftUI's `popover` presented as a popover on iPhone; UIKit's
/// `UIPopoverPresentationController`.
#[composable]
pub fn LiquidPopover<A>(
    modifier: Modifier,
    presented: bool,
    on_dismiss_request: impl Fn() + 'static,
    anchor_content: A,
    content: impl Fn() + 'static,
) where
    A: FnMut() + 'static,
{
    let on_dismiss: Rc<dyn Fn(DismissReason)> = Rc::new(move |_| on_dismiss_request());
    let anchor = PopoverAnchor(modifier, anchor_content);
    if let Some(motion) = rememberCardMotion(presented) {
        PopoverCard(anchor, motion, on_dismiss, Rc::new(content));
    }
}

// Composes `anchor_content` and returns its window rectangle.
#[composable]
pub(super) fn PopoverAnchor(modifier: Modifier, anchor_content: impl FnMut() + 'static) -> Rect {
    let anchor = rememberMutableStateOf(|| Rect::EMPTY);
    Box(
        modifier.report_window_rect_state(anchor),
        BoxSpec::default(),
        anchor_content,
    );
    anchor.get()
}

// How much of a card is there.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct CardMotion {
    // The share of its size that the card has.
    size: State<f32>,
    // Whether the card shrinks on its way out. It takes no input then.
    pub(super) closing: bool,
}

// The motion of a card, `None` while there is no card. The card stays until it
// shrank to nothing.
#[composable(no_skip)]
pub(super) fn rememberCardMotion(presented: bool) -> Option<CardMotion> {
    let there = rememberMutableStateOf(|| false);
    let (target, damping) = if presented {
        (1.0, OPENING_DAMPING)
    } else {
        (0.0, CLOSING_DAMPING)
    };
    let size = animate_float_as_state_with_initial(
        0.0,
        target,
        spring(damping, MOTION_STIFFNESS),
        "liquid-popover",
    );
    let shrunk = derivedStateOf(move || size.get() <= 0.0).get();
    SideEffect(move || {
        if presented {
            there.set(true);
        } else if shrunk {
            there.set(false);
        }
    });
    (presented || there.get()).then_some(CardMotion {
        size,
        closing: !presented,
    })
}

// The modal card at its place by `anchor`, its glass face and tail behind
// `content`. The card stays transparent until its size is known.
#[composable(no_skip)]
pub(super) fn PopoverCard(
    anchor: Rect,
    CardMotion { size, closing }: CardMotion,
    on_dismiss: Rc<dyn Fn(DismissReason)>,
    content: Rc<dyn Fn()>,
) {
    let measured = rememberMutableStateOf(|| Size::ZERO);
    let card = measured.get();
    let viewport = local_popup_viewport().current().get();
    let placement = PopoverPlacement::new(anchor, card, viewport, window_insets().combined());
    let spec = DialogSpec {
        apply_window_insets: false,
        alignment: Alignment::TOP_START,
        offset: Point::new(placement.node.x, placement.node.y),
        ..DialogSpec::default()
    };
    let shown = card.width > 0.0 && card.height > 0.0;
    DialogWithScrim(
        spec,
        Color::TRANSPARENT,
        move |reason| {
            if !closing {
                on_dismiss(reason);
            }
        },
        move || {
            let content = Rc::clone(&content);
            let (left, top, right, bottom) = placement.tail_space();
            Box(
                Modifier::empty()
                    .graphics_layer(move || {
                        let size = if shown { size.value().max(0.0) } else { 0.0 };
                        GraphicsLayer {
                            alpha: size.min(1.0),
                            scale: size,
                            transform_origin: placement.tail_origin(),
                            ..Default::default()
                        }
                    })
                    .glass_effect_with(card_material().no_clip(), move || placement.dynamics())
                    .padding_each(left, top, right, bottom),
                BoxSpec::default(),
                move || {
                    let content = Rc::clone(&content);
                    Box(
                        Modifier::empty().report_size_state(measured),
                        BoxSpec::default(),
                        move || content(),
                    );
                },
            );
        },
    );
}

// The card's face, fitted to the native popover over the checkerboard: the
// alert's face with saturation 2.2, the backdrop blurred by 24 points under
// white at 65% in light mode, or by 32 points under gray 74 at 43.5% in dark
// mode, which keeps 32 over black; a shadow wider and fainter than the
// alert's.
fn card_material() -> Glass {
    let colors = liquid_colors();
    let (blur, tint) = if colors.is_dark {
        (32.0, Color::from_rgba_u8(74, 74, 74, 111))
    } else {
        (24.0, Color::from_rgba_u8(255, 255, 255, 166))
    };
    alert_dialog::card_material(&colors)
        .blur_radius(blur)
        .tint(tint)
        .saturation(2.2)
        .shadow_style(GlassShadow::new(
            Color::BLACK.with_alpha(0.13),
            44.0,
            8.0,
            1.5,
        ))
}

// Where the card and its tail go: the glass node in window coordinates, the
// card inside it and the tail it leaves the card by.
#[derive(Clone, Copy, PartialEq)]
struct PopoverPlacement {
    node: Rect,
    card: Rect,
    tail: GlassTail,
}

impl PopoverPlacement {
    fn new(anchor: Rect, card: Size, viewport: Size, insets: EdgeInsets) -> Self {
        let area = PopupArea::from_viewport(viewport, insets, EDGE).unwrap_or_else(|| {
            PopupArea::from_bounds(Rect {
                x: insets.left + EDGE,
                y: insets.top + EDGE,
                width: viewport.width - insets.left - insets.right - EDGE * 2.0,
                height: viewport.height - insets.top - insets.bottom - EDGE * 2.0,
            })
        });
        let room_left = area.room(anchor, PopupSide::Left);
        let room_right = area.room(anchor, PopupSide::Right);
        let room_above = area.room(anchor, PopupSide::Above);
        let room_below = area.room(anchor, PopupSide::Below);
        let horizontal = if room_right >= room_left {
            PopupSide::Right
        } else {
            PopupSide::Left
        };
        let vertical_fallback = if room_above >= room_below {
            PopupSide::Above
        } else {
            PopupSide::Below
        };
        let candidates = [
            PopupCandidate::new(horizontal, TAIL_HEIGHT),
            PopupCandidate::above(TAIL_HEIGHT),
        ];
        let placed = place_beside_anchor(
            anchor,
            card,
            Some(area),
            AnchorPlacement {
                candidates: &candidates,
                fallback: PopupCandidate::new(vertical_fallback, TAIL_HEIGHT),
                cross_align: PopupCrossAlign::Center,
                clamp: PopupClamp::CrossAxisOnly,
            },
        );
        let edge = tail_edge_for_side(placed.side);
        let tip = tail_tip(edge, anchor, placed.bounds);
        let node = node_around(edge, placed.bounds);
        Self {
            node,
            card: Rect {
                x: placed.bounds.x - node.x,
                y: placed.bounds.y - node.y,
                ..placed.bounds
            },
            tail: GlassTail {
                tip: (tip.x - node.x, tip.y - node.y),
                edge,
                height: TAIL_HEIGHT,
                tip_radius: TAIL_TIP_RADIUS,
                base_radius: TAIL_BASE_RADIUS,
            },
        }
    }

    // The padding that leaves the tail's side of the glass node to the tail.
    fn tail_space(self) -> (f32, f32, f32, f32) {
        match self.tail.edge {
            GlassTailEdge::Left => (TAIL_HEIGHT, 0.0, 0.0, 0.0),
            GlassTailEdge::Top => (0.0, TAIL_HEIGHT, 0.0, 0.0),
            GlassTailEdge::Right => (0.0, 0.0, TAIL_HEIGHT, 0.0),
            GlassTailEdge::Bottom => (0.0, 0.0, 0.0, TAIL_HEIGHT),
        }
    }

    // The tip of the tail as shares of the glass node.
    fn tail_origin(self) -> TransformOrigin {
        TransformOrigin::new(
            self.tail.tip.0 / self.node.width.max(1.0),
            self.tail.tip.1 / self.node.height.max(1.0),
        )
    }

    fn dynamics(self) -> GlassDynamics {
        let card = self.card;
        GlassDynamics {
            morph: Some(GlassMorph {
                node_size: (self.node.width, self.node.height),
                primary: (
                    card.x + card.width * 0.5,
                    card.y + card.height * 0.5,
                    card.width,
                    card.height,
                    CARD_RADIUS,
                ),
                tail: Some(self.tail),
                ..GlassMorph::default()
            }),
            ..GlassDynamics::default()
        }
    }
}

// The card's edge that faces the anchor for the chosen popup side.
fn tail_edge_for_side(side: PopupSide) -> GlassTailEdge {
    match side {
        PopupSide::Right => GlassTailEdge::Left,
        PopupSide::Left => GlassTailEdge::Right,
        PopupSide::Above => GlassTailEdge::Bottom,
        PopupSide::Below => GlassTailEdge::Top,
    }
}

// The tail's tip on the anchor's facing edge, kept off the card's rounded corners.
fn tail_tip(edge: GlassTailEdge, anchor: Rect, card: Rect) -> Point {
    let along = |value: f32, start: f32, length: f32| {
        value
            .min(start + length - CARD_RADIUS)
            .max(start + CARD_RADIUS)
    };
    let middle = Point::new(
        anchor.x + anchor.width * 0.5,
        anchor.y + anchor.height * 0.5,
    );
    match edge {
        GlassTailEdge::Left => Point::new(
            anchor.x + anchor.width,
            along(middle.y, card.y, card.height),
        ),
        GlassTailEdge::Right => Point::new(anchor.x, along(middle.y, card.y, card.height)),
        GlassTailEdge::Bottom => Point::new(along(middle.x, card.x, card.width), anchor.y),
        GlassTailEdge::Top => Point::new(
            along(middle.x, card.x, card.width),
            anchor.y + anchor.height,
        ),
    }
}

// The glass node: `card` grown by the tail on `edge`.
fn node_around(edge: GlassTailEdge, card: Rect) -> Rect {
    match edge {
        GlassTailEdge::Left => Rect {
            x: card.x - TAIL_HEIGHT,
            width: card.width + TAIL_HEIGHT,
            ..card
        },
        GlassTailEdge::Right => Rect {
            width: card.width + TAIL_HEIGHT,
            ..card
        },
        GlassTailEdge::Bottom => Rect {
            height: card.height + TAIL_HEIGHT,
            ..card
        },
        GlassTailEdge::Top => Rect {
            y: card.y - TAIL_HEIGHT,
            height: card.height + TAIL_HEIGHT,
            ..card
        },
    }
}
