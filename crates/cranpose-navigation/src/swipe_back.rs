use std::{cell::Cell, rc::Rc};

use cranpose_core::remember;
use cranpose_services::{
    BackEdge, BackEvent, BackGesture, back_interception_enabled, push_back_gesture,
    push_back_request,
};
use cranpose_ui::{
    Axis, Box, BoxSpec, Modifier, NestedScroll, NestedScrollConnection, NestedScrollSource, Size,
    composable, local_layout_direction, rememberScrollableState,
};

/// The share of the width past which letting go goes back, as with the edge
/// swipe of iOS.
const COMMIT_PROGRESS: f32 = 0.3;
/// The speed, in points per second, of a flick that goes back however short,
/// or stays when it goes the other way.
const COMMIT_VELOCITY: f32 = 300.0;

/// What a sideways drag over the area has moved so far.
struct BackSwipe {
    size: Rc<Cell<Size>>,
    // Toward the end of the line: to the right, or to the left in a
    // right-to-left layout.
    travel: Cell<f32>,
    is_rtl: Cell<bool>,
}

impl BackSwipe {
    fn event(&self) -> BackEvent {
        BackEvent {
            progress: self.travel.get() / self.size.get().width.max(1.0),
            edge: if self.is_rtl.get() {
                BackEdge::Right
            } else {
                BackEdge::Left
            },
        }
    }

    fn is_moving(&self) -> bool {
        self.travel.get() > 0.0
    }

    fn toward_end(&self, amount: f32) -> f32 {
        if self.is_rtl.get() { -amount } else { amount }
    }

    fn drag_by(&self, amount: f32) -> f32 {
        let from = self.travel.get();
        let to = (from + self.toward_end(amount)).clamp(0.0, self.size.get().width);
        if to == from {
            return 0.0;
        }
        self.travel.set(to);
        push_back_gesture(if from <= 0.0 {
            BackGesture::Started(self.event())
        } else if to > 0.0 {
            BackGesture::Progressed(self.event())
        } else {
            BackGesture::Cancelled
        });
        self.toward_end(to - from)
    }

    fn release(&self, velocity: f32) {
        let progress = self.event().progress;
        self.travel.set(0.0);
        let velocity = self.toward_end(velocity);
        let goes_back = if velocity.abs() >= COMMIT_VELOCITY {
            velocity > 0.0
        } else {
            progress >= COMMIT_PROGRESS
        };
        if goes_back {
            push_back_request();
        } else {
            push_back_gesture(BackGesture::Cancelled);
        }
    }
}

impl NestedScrollConnection for BackSwipe {
    fn on_pre_scroll(&self, axis: Axis, available: f32, source: NestedScrollSource) -> f32 {
        // A screen that is on its way comes back before its content moves.
        if axis == Axis::Horizontal && source == NestedScrollSource::Drag && self.is_moving() {
            self.drag_by(available)
        } else {
            0.0
        }
    }

    fn on_post_scroll(
        &self,
        axis: Axis,
        _consumed: f32,
        available: f32,
        source: NestedScrollSource,
    ) -> f32 {
        if axis == Axis::Horizontal
            && source == NestedScrollSource::Drag
            && self.toward_end(available) > 0.0
            && back_interception_enabled()
        {
            self.drag_by(available)
        } else {
            0.0
        }
    }

    fn on_pre_fling(&self, axis: Axis, velocity: f32) -> f32 {
        if axis == Axis::Horizontal && self.is_moving() {
            self.release(velocity);
            velocity
        } else {
            0.0
        }
    }
}

/// Goes back when a finger drags `content` to the right from anywhere on it,
/// or to the left in a right-to-left layout.
///
/// The drag is an interactive back gesture like the edge swipe of iOS: each
/// step goes through [`push_back_gesture`] to the innermost
/// [`PredictiveBackHandler`](cranpose_services::PredictiveBackHandler), a
/// [`NavHost`](crate::NavHost) among them, and letting go past 30% of the width
/// or with a flick ends in [`push_back_request`]. While no handler waits for
/// the back gesture the drag does nothing.
///
/// Content that takes sideways drags keeps them: a slider, a row that opens on
/// its actions, selected text. A pager or a sideways list leaves the drag to
/// the area once it stands at its start.
///
/// A dialog has its own pointer input, so an area around the page beneath
/// does not reach into it. A dialog that goes back the same way has an area
/// of its own.
#[composable]
pub fn SwipeBackArea(modifier: Modifier, content: impl Fn() + 'static) {
    let swipe = remember(|| {
        Rc::new(BackSwipe {
            size: Rc::default(),
            travel: Cell::new(0.0),
            is_rtl: Cell::new(false),
        })
    })
    .with(Rc::clone);
    swipe
        .is_rtl
        .set(local_layout_direction().current().is_rtl());
    // It moves nothing itself and so leaves every drag to the connection.
    let idle = rememberScrollableState(|_| 0.0);
    let size = Rc::clone(&swipe.size);
    NestedScroll(swipe, move || {
        Box(
            modifier
                .report_size(size)
                .scrollable(Axis::Horizontal, idle),
            BoxSpec::default(),
            content,
        );
    });
}
