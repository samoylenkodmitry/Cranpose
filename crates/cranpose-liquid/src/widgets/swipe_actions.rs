use std::{cell::Cell, rc::Rc};

use cranpose_core::{SideEffect, derivedStateOf, rememberMutableStateOf, with_current_composer};
use cranpose_foundation::SemanticsCustomAction;
use cranpose_macros::composable;
use cranpose_services::{HapticFeedback, default_haptics};
use cranpose_ui::{
    Indication, LayoutDirection, Modifier, Point, Rect, SharedText, Size, local_layout_direction,
    text::{AnnotatedString, TextStyle, measure_text},
    widgets::{Box, BoxSpec},
};
use cranpose_ui_graphics::{Brush, Color, CompositingStrategy, CornerRadii, GraphicsLayer};
use cranpose_ui_layout::Axis;

use super::{
    content_scope::ScopeContent,
    label_button::LabelButton,
    swipe_drag::{Edge, PillMotion, Place, Reveal, SwipeDrag},
};
use crate::theme::liquid_typography;

// The iOS 27 swipe actions, measured on the simulator at 3x in a 44 point
// row: each action is a pill 9 points shorter than the row, filled with its
// tint, under a white 13 point label. The pills sit 10 points from each
// other, from the row's edge and from the content. Every pill on a side takes
// the width of the side's widest label and 12 points on each side of it.
const PILL_INSET: f32 = 4.5;
const LABEL_PADDING: f32 = 12.0;

struct SwipeAction {
    edge: Edge,
    label: SharedText,
    tint: Color,
    on_click: Rc<dyn Fn()>,
}

/// The scope a [`LiquidSwipeActions`] row's actions are declared in.
pub struct LiquidSwipeActionsScope {
    actions: ScopeContent<SwipeAction>,
    full_swipe: Rc<Cell<bool>>,
}

impl LiquidSwipeActionsScope {
    /// An action at the row's trailing edge, filled with `tint`, which a swipe
    /// toward the leading edge shows. The first one sits at the edge.
    pub fn trailing(
        &self,
        label: impl Into<SharedText>,
        tint: Color,
        on_click: impl Fn() + 'static,
    ) {
        self.push(Edge::Trailing, label.into(), tint, Rc::new(on_click));
    }

    /// An action at the row's leading edge, filled with `tint`, which a swipe
    /// toward the trailing edge shows. The first one sits at the edge.
    pub fn leading(
        &self,
        label: impl Into<SharedText>,
        tint: Color,
        on_click: impl Fn() + 'static,
    ) {
        self.push(Edge::Leading, label.into(), tint, Rc::new(on_click));
    }

    /// Whether a swipe across the whole row runs the first action of its edge,
    /// as it does unless this says otherwise: SwiftUI's `allowsFullSwipe`.
    pub fn allows_full_swipe(&self, allows: bool) {
        self.full_swipe.set(allows);
    }

    fn push(&self, edge: Edge, label: SharedText, tint: Color, on_click: Rc<dyn Fn()>) {
        self.actions.push(SwipeAction {
            edge,
            label,
            tint,
            on_click,
        });
    }
}

/// A row whose content slides aside under a horizontal swipe to show action
/// buttons along its edges. The row rests open on its actions; a tap on one
/// runs it and closes the row. A swipe across most of the row runs the first
/// action. Readers find every action among the row's custom actions.
///
/// SwiftUI's `swipeActions` and UIKit's `UISwipeActionsConfiguration`.
#[composable]
pub fn LiquidSwipeActions(
    modifier: Modifier,
    actions: impl FnOnce(&LiquidSwipeActionsScope),
    content: impl Fn() + 'static,
) {
    // Only this shell is generic, so every call site shares the body below.
    let full_swipe = Rc::new(Cell::new(true));
    let allowed = Rc::clone(&full_swipe);
    let actions = ScopeContent::collect(
        |actions| LiquidSwipeActionsScope {
            actions,
            full_swipe: allowed,
        },
        actions,
    );
    let (leading, trailing): (Vec<_>, Vec<_>) = actions
        .into_iter()
        .partition(|action| action.edge == Edge::Leading);
    // Readers hear the trailing actions first.
    SwipeRow(
        modifier,
        [trailing.into(), leading.into()],
        full_swipe.get(),
        Rc::new(content),
    );
}

fn reveal(actions: &[SwipeAction], full_swipe: bool, style: &TextStyle) -> Option<Reveal> {
    let edge = actions.first()?.edge;
    let widest = actions
        .iter()
        .map(|action| measure_text(&AnnotatedString::from(action.label.as_str()), style).width)
        .fold(0.0_f32, f32::max);
    Some(Reveal {
        edge,
        count: u16::try_from(actions.len()).map_or(f32::MAX, f32::from),
        pill: widest + 2.0 * LABEL_PADDING,
        full_swipe,
    })
}

#[composable(no_skip)]
fn SwipeRow(
    modifier: Modifier,
    sides: [Rc<[SwipeAction]>; 2],
    full_swipe: bool,
    content: Rc<dyn Fn()>,
) {
    let mut style = liquid_typography().footnote;
    style.span_style.color = Some(Color::WHITE);
    let reveals = sides
        .each_ref()
        .map(|side| reveal(side, full_swipe, &style));
    let row = rememberMutableStateOf(|| Size::ZERO);
    let drag = with_current_composer(|composer| {
        let runtime = composer.runtime_handle();
        composer
            .remember(move || Rc::new(SwipeDrag::new(runtime, row)))
            .with(Rc::clone)
    });
    let first = sides.clone();
    drag.update(
        reveals,
        Rc::new(move |edge| {
            let mut firsts = first.iter().filter_map(|side| side.first());
            if let Some(action) = firsts.find(|action| action.edge == edge) {
                (action.on_click)();
            }
        }),
    );
    let readers: Rc<[SemanticsCustomAction]> = sides
        .iter()
        .flat_map(|side| side.iter())
        .map(|action| {
            let on_click = Rc::clone(&action.on_click);
            SemanticsCustomAction::new(action.label.as_str().to_owned(), move || on_click())
        })
        .collect();
    let released = Rc::clone(&drag);
    Box(
        modifier
            .clip_to_bounds()
            .report_size_state(row)
            .anchored_draggable_with_fling_behavior(
                Axis::Horizontal,
                drag.state.clone(),
                move |velocity| released.release(velocity),
            )
            .stable_semantics(move |config| {
                config.custom_actions.extend(readers.iter().cloned());
            }),
        BoxSpec::default(),
        move || {
            let moved = Rc::clone(&drag);
            let content = Rc::clone(&content);
            Box(
                Modifier::empty()
                    .fill_max_size()
                    .offset_with(move || Point::new(moved.offset(), 0.0)),
                BoxSpec::default(),
                move || content(),
            );
            CloseOverlay(Rc::clone(&drag));
            ArmFirst(Rc::clone(&drag));
            for (side, reveal) in sides.iter().zip(reveals) {
                if let Some(reveal) = reveal {
                    Pills(Rc::clone(side), reveal, style.clone(), Rc::clone(&drag));
                }
            }
        },
    );
}

// While the row is open, a tap on its content closes it.
#[composable(no_skip)]
fn CloseOverlay(drag: Rc<SwipeDrag>) {
    if drag.state.settled_value() != Place::Closed {
        Box(
            Modifier::empty()
                .fill_max_size()
                .clickable_with_indication(Indication::NONE, move |_| {
                    drag.state.animate_to(Place::Closed);
                })
                .hide_from_accessibility(),
            BoxSpec::default(),
            || {},
        );
    }
}

// Arms the first action while a finger holds the row far enough aside.
#[composable(no_skip)]
fn ArmFirst(drag: Rc<SwipeDrag>) {
    let held = Rc::clone(&drag);
    let armed = derivedStateOf(move || held.is_armed()).get();
    SideEffect(move || {
        if drag.arm(armed) {
            default_haptics().perform(HapticFeedback::ImpactLight);
        }
    });
}

// The pills of one edge, there while the content stands aside. The first action
// of a side sits at its edge.
#[composable(no_skip)]
fn Pills(actions: Rc<[SwipeAction]>, reveal: Reveal, style: TextStyle, drag: Rc<SwipeDrag>) {
    let moved = Rc::clone(&drag);
    if !derivedStateOf(move || moved.shows(reveal.edge)).get() {
        return;
    }
    Box(
        Modifier::empty().fill_max_size(),
        BoxSpec::default().content_alignment(reveal.edge.alignment()),
        move || {
            for (index, action) in (0_u16..).map(f32::from).zip(actions.iter()) {
                Pill(action, reveal, index, style.clone(), Rc::clone(&drag));
            }
        },
    );
}

#[composable(no_skip)]
fn Pill(action: &SwipeAction, reveal: Reveal, index: f32, style: TextStyle, drag: Rc<SwipeDrag>) {
    let motion = with_current_composer(|composer| {
        let runtime = composer.runtime_handle();
        composer
            .remember(move || Rc::new(PillMotion::new(runtime)))
            .with(Rc::clone)
    });
    FollowDrag(Rc::clone(&drag), Rc::clone(&motion), reveal, index);
    let (size, light) = (motion.size.borrow().state(), motion.light.borrow().state());
    let right_to_left = local_layout_direction().current() == LayoutDirection::Rtl;
    let content_on_left = (reveal.edge == Edge::Trailing) != right_to_left;
    let tint = action.tint;
    let on_click = Rc::clone(&action.on_click);
    let (placed, drawn) = (Rc::clone(&drag), Rc::clone(&drag));
    LabelButton(
        Modifier::empty()
            .offset_with(move || {
                let place = placed.pill_place(reveal, index);
                Point::new(reveal.edge.sign() * place.node, 0.0)
            })
            .graphics_layer(move || GraphicsLayer {
                scale: size.value().max(0.0),
                alpha: light.value().clamp(0.0, 1.0),
                // The label lies on an even pill, so each takes the opacity.
                compositing_strategy: CompositingStrategy::ModulateAlpha,
                ..GraphicsLayer::default()
            })
            .padding_each(0.0, PILL_INSET, 0.0, PILL_INSET)
            .width(reveal.pill)
            .fill_max_height()
            .draw_behind(move |scope| {
                let place = drawn.pill_place(reveal, index);
                let size = scope.size();
                let left = if content_on_left {
                    place.inner
                } else {
                    place.outer
                };
                let pill = Rect {
                    x: -left,
                    y: 0.0,
                    width: size.width + place.inner + place.outer,
                    height: size.height,
                };
                let corners = CornerRadii::uniform(size.height * 0.5);
                scope.draw_round_rect_at(pill, Brush::solid(tint), corners);
            }),
        action.label.as_str(),
        style,
        move || {
            on_click();
            drag.state.animate_to(Place::Closed);
        },
    );
}

// Composes alone while the content moves.
#[composable(no_skip)]
fn FollowDrag(drag: Rc<SwipeDrag>, motion: Rc<PillMotion>, reveal: Reveal, index: f32) {
    drag.move_pill(&motion, reveal, index);
}
